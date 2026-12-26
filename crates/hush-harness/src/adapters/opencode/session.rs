//! Joins one server to the channels of a session.

use super::{
    catalog::{Catalog, check_version, location},
    decode::{Asked, Decoder, form_answer, model_name, notice, refusal, stored_outcome},
    http::{CallError, Client, encode},
    rules::{self, Risk},
    server::{Feed, Server, exit_message, listen},
    tools::mcp_prefix,
};
use crate::{
    Command, Event, HarnessError, Launch, ModelChoice, SessionIo, TurnOutcome, prompt::one_line,
};
use hush_core::{
    harness::{Effort, Permission},
    request::Answer,
    transcript::NoticeLevel,
};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::PathBuf, time::Duration};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, sleep_until, timeout},
};

/// How long the first connection to the events may take.
const LISTENING: Duration = Duration::from_secs(20);
/// How long to wait for hush's MCP servers. The session works without them.
const MCP: Duration = Duration::from_secs(20);

const NOT_OURS: &str = "Nobody can answer this. Continue without it.";

/// Run a session until it is closed or its server is gone. `patience` is how long an
/// interrupted turn may take to end.
pub async fn run(launch: Launch, mut server: Server, mut io: SessionIo, patience: Duration) {
    let pid = server.process.pid;
    let _ = io.events.send(Event::Process { pid }).await;
    let mut early = VecDeque::new();
    let opened = tokio::select! {
        opened = open(&launch, &mut server, &io.events) => Some(opened),
        () = close_requested(&mut io.commands, &mut early) => None,
    };
    let error = match opened {
        None => None,
        Some(Err(e)) => Some(e.to_string()),
        Some(Ok(open)) => {
            let driver = Driver {
                launch,
                server,
                io,
                early,
                open,
                patience,
                stopping: None,
                allowed: vec![],
                notices: 0,
            };
            return driver.run().await;
        }
    };
    server.stop().await;
    let mut last = vec![];
    if let Some(message) = &error
        && early.iter().any(|c| matches!(c, Command::Prompt { .. }))
    {
        let message = message.clone();
        last.push(Event::TurnStarted);
        last.push(Event::TurnEnded(TurnOutcome::Failed { message }));
    }
    last.push(Event::Closed { error });
    for event in last {
        let _ = io.events.send(event).await;
    }
}

/// Keep commands that come before the session is ready. Returns when it should close.
async fn close_requested(commands: &mut mpsc::Receiver<Command>, early: &mut VecDeque<Command>) {
    loop {
        match commands.recv().await {
            None | Some(Command::Close) => return,
            Some(command) => early.push_back(command),
        }
    }
}

/// A session on a running server.
struct Open {
    client: Client,
    feed: mpsc::UnboundedReceiver<Feed>,
    catalog: Catalog,
    decoder: Decoder,
    /// The session's id at OpenCode.
    root: String,
    agent: String,
    model: Option<String>,
    /// The choice OpenCode was started with or has taken since. `None` once it may or
    /// may not have taken one.
    using: Option<ModelChoice>,
    /// Named after its first prompt. Without a name OpenCode asks a model for one.
    named: bool,
    /// Problems to show once the session is ready.
    warnings: Vec<String>,
}

async fn open(
    launch: &Launch,
    server: &mut Server,
    events: &mpsc::Sender<Event>,
) -> Result<Open, HarnessError> {
    let first = server.process.pid;
    let client = server.connect(launch).await?;
    let pid = server.process.pid;
    if pid != first {
        let _ = events.send(Event::Process { pid }).await;
    }
    check_version(&client).await?;
    let mut feed = listen(client.clone());
    match timeout(LISTENING, feed.recv()).await {
        Ok(Some(Feed::Connected)) => {}
        _ => return Err(HarnessError::Protocol("OpenCode sends no events.".into())),
    }

    let spec = &launch.spec;
    let catalog = Catalog::load(&client, &launch.cwd, spec.model.as_deref()).await?;
    let mut warnings = missing_servers(&client, launch).await;
    let plan = spec.permission == Permission::Plan;
    let agent = if plan {
        Some("plan")
    } else {
        catalog.default_agent()
    };
    let agent = agent.unwrap_or("build").to_string();
    let rules = catalog.rules(&agent);
    if rules.is_empty() {
        let why = format!("OpenCode has no agent named {agent}.");
        return Err(HarnessError::Protocol(why));
    }
    let rules = rules::session(&rules, spec.permission, &launch.mcp, &[]);

    // A session keeps its model, so one that is resumed without a choice does too.
    let resumed = match &launch.resume {
        Some(id) => Some(resume(&client, id, &agent, &rules).await?),
        None => None,
    };
    let own = resumed.as_ref().and_then(|s| model_name(&s["model"]));
    let model = spec.model.clone().or(own);
    let model = model.or(catalog.default_model().map(Into::into));
    let chosen = spec.model.is_some() || spec.effort.is_some();
    let picked = choose(&catalog, model.as_deref(), spec.effort, &mut warnings);
    let picked = picked.filter(|_| chosen);
    let using = ModelChoice {
        model: spec.model.clone().filter(|_| picked.is_some()),
        effort: picked.as_ref().and_then(|(_, effort)| *effort),
    };
    let reference = picked.map(|(reference, _)| reference);

    let session = match resumed {
        Some(session) => {
            if let Some(reference) = reference {
                select_model(&client, &session["id"], reference).await?;
            }
            session
        }
        None => {
            let mut body = json!({
                "title": "hush",
                "agent": agent,
                "location": {"directory": launch.cwd},
                "permissions": rules,
            });
            if let Some(reference) = reference {
                body["model"] = reference;
            }
            let created = client.call("POST", "/api/session", Some(&body)).await?;
            created["data"].clone()
        }
    };
    let Some(root) = session["id"].as_str().map(String::from) else {
        let why = "OpenCode created a session without an id.";
        return Err(HarnessError::Protocol(why.into()));
    };
    let mcp = mcp_names(&client, launch).await;
    let cwd = session["location"]["directory"].as_str();
    let cwd = cwd.map_or_else(|| launch.cwd.clone(), PathBuf::from);
    let mut decoder = Decoder::new(root.clone(), cwd, mcp, catalog.windows());
    decoder.read = Some(crate::approval::read_file);
    Ok(Open {
        decoder,
        named: launch.resume.is_some(),
        client,
        feed,
        catalog,
        root,
        agent,
        model,
        using: Some(using),
        warnings,
    })
}

async fn resume(
    client: &Client,
    id: &str,
    agent: &str,
    rules: &[Value],
) -> Result<Value, HarnessError> {
    let path = session_path(id, "");
    let session = match client.call("GET", &path, None).await {
        Err(CallError {
            status: Some(404), ..
        }) => {
            let why = format!("OpenCode no longer has the session {id}.");
            return Err(HarnessError::Protocol(why));
        }
        answer => answer?["data"].clone(),
    };
    let rules = json!({"permissions": rules});
    client.call("PATCH", &path, Some(&rules)).await?;
    let agent = json!({"agent": agent});
    client
        .call("POST", &session_path(id, "/agent"), Some(&agent))
        .await?;
    Ok(session)
}

async fn select_model(client: &Client, id: &Value, reference: Value) -> Result<(), CallError> {
    let path = session_path(id.as_str().unwrap_or_default(), "/model");
    let body = json!({"model": reference});
    client.call("POST", &path, Some(&body)).await.map(drop)
}

/// How to name the model to OpenCode, and the effort it will have.
fn choose(
    catalog: &Catalog,
    model: Option<&str>,
    effort: Option<Effort>,
    warnings: &mut Vec<String>,
) -> Option<(Value, Option<Effort>)> {
    let (reference, offered) = catalog.reference(model?, effort)?;
    if !offered {
        let model = model.unwrap_or_default();
        warnings.push(format!(
            "{model} does not offer this effort, so it runs with its default."
        ));
    }
    Some((reference, effort.filter(|_| offered)))
}

async fn mcp_status(client: &Client, launch: &Launch) -> Vec<Value> {
    let path = format!("/api/mcp?{}", location(&launch.cwd));
    let answer = client.call("GET", &path, None).await;
    let servers = answer.ok().and_then(|a| a["data"].as_array().cloned());
    servers.unwrap_or_default()
}

async fn mcp_names(client: &Client, launch: &Launch) -> Vec<String> {
    let servers = mcp_status(client, launch).await;
    let names = servers.iter().filter_map(|s| s["name"].as_str());
    names.map(mcp_prefix).collect()
}

/// Wait for the session's own MCP servers, so that the first prompt can use them.
/// Returns a line for each that did not come up.
async fn missing_servers(client: &Client, launch: &Launch) -> Vec<String> {
    let started = Instant::now();
    let mut waiting: Vec<&str> = launch.mcp.iter().map(|s| s.name.as_str()).collect();
    let mut missing = vec![];
    while !waiting.is_empty() {
        let servers = mcp_status(client, launch).await;
        let late = started.elapsed() > MCP;
        waiting.retain(|name| {
            let server = servers.iter().find(|s| s["name"] == *name);
            let status = server.map(|s| &s["status"]);
            let why = match status.and_then(|s| s["status"].as_str()) {
                Some("connected") => return false,
                None | Some("pending") if !late => return true,
                None | Some("pending") => "it does not answer",
                Some(other) => status.and_then(|s| s["error"].as_str()).unwrap_or(other),
            };
            let why = one_line(why, 300);
            missing.push(format!("The MCP server {name} is not available: {why}"));
            false
        });
        if !waiting.is_empty() {
            sleep(Duration::from_millis(100)).await;
        }
    }
    missing
}

fn session_path(id: &str, rest: &str) -> String {
    format!("/api/session/{}{rest}", encode(id, ""))
}

/// An interrupt under way.
struct Stopping {
    until: Instant,
    /// OpenCode ignores an interrupt that comes before it has started on the prompt, so
    /// it is repeated.
    again: Instant,
}

struct Driver {
    launch: Launch,
    server: Server,
    io: SessionIo,
    /// Commands that came while the session was starting.
    early: VecDeque<Command>,
    open: Open,
    patience: Duration,
    stopping: Option<Stopping>,
    /// Rules from answers of "always", for this session only.
    allowed: Vec<Value>,
    notices: u64,
}

impl Driver {
    async fn run(mut self) {
        let ready = Event::Ready {
            session: Some(self.open.root.clone()),
            model: self.open.model.clone(),
        };
        self.emit(vec![ready]).await;
        for warning in std::mem::take(&mut self.open.warnings) {
            self.notify(NoticeLevel::Warning, warning).await;
        }
        self.warn_of_risk().await;
        let (outcome, error) = self.serve().await;
        self.server.stop().await;
        let events = self.open.decoder.finish(outcome);
        self.emit(events).await;
        self.emit(vec![Event::Closed { error }]).await;
    }

    /// Returns how a turn still running ends, and why the session closes.
    async fn serve(&mut self) -> (TurnOutcome, Option<String>) {
        loop {
            let again = self.stopping.as_ref().map(|s| s.again.min(s.until));
            tokio::select! {
                command = next_command(&mut self.early, &mut self.io.commands) => match command {
                    None | Some(Command::Close) => return (TurnOutcome::Interrupted, None),
                    Some(command) => self.obey(command).await,
                },
                feed = self.open.feed.recv() => match feed {
                    Some(Feed::Event(event)) => self.on_event(&event).await,
                    Some(Feed::Connected) => self.catch_up().await,
                    None => return failed("OpenCode stopped sending events.".into()),
                },
                line = self.server.process.next_line() => match line {
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => return self.crashed().await,
                },
                () = sleep_until(again.unwrap_or_else(Instant::now)), if again.is_some() => {
                    if self.stopping.as_ref().is_some_and(|s| s.until <= Instant::now()) {
                        let why = "OpenCode did not stop when asked, so hush ended it.";
                        return (TurnOutcome::Interrupted, Some(why.into()));
                    }
                    self.interrupt().await;
                }
            }
            if !self.open.decoder.in_turn() {
                self.stopping = None;
            }
        }
    }

    async fn crashed(&mut self) -> (TurnOutcome, Option<String>) {
        // What it said before it went may still be on the way.
        while let Ok(Some(feed)) = timeout(Duration::from_millis(150), self.open.feed.recv()).await
        {
            if let Feed::Event(event) = feed {
                let events = self.open.decoder.decode(&event);
                self.emit(events).await;
            }
        }
        let (code, stderr) = self.server.process.wait().await;
        failed(exit_message(code, &stderr))
    }

    async fn emit(&self, events: Vec<Event>) {
        for event in events {
            // The daemon going away also closes `commands`, which ends the session.
            let _ = self.io.events.send(event).await;
        }
    }

    async fn notify(&mut self, level: NoticeLevel, text: String) {
        self.notices += 1;
        let key = format!("hush/{}", self.notices);
        self.emit(vec![notice(key, None, level, text)]).await;
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<(), CallError> {
        let answer = self.open.client.call(method, path, body.as_ref()).await;
        answer.map(drop)
    }

    fn risk(&self) -> Option<Risk> {
        let model = self.open.model.as_deref()?;
        self.open.catalog.risk(model)
    }

    async fn warn_of_risk(&mut self) {
        if let Some(Risk::Unclear(text) | Risk::Forbidden(text)) = self.risk() {
            self.notify(NoticeLevel::Warning, text.into()).await;
        }
    }

    async fn obey(&mut self, command: Command) {
        match command {
            Command::Prompt { text, images } => {
                let events = self.open.decoder.begin_turn();
                self.emit(events).await;
                let sent = match self.risk() {
                    Some(Risk::Forbidden(why)) => Err(why.into()),
                    _ => self.prompt(&text, &images).await.map_err(|e| {
                        let why = one_line(&e.message, 500);
                        format!("OpenCode did not take the prompt: {why}")
                    }),
                };
                match sent {
                    Ok(id) => self.open.decoder.accepted(id),
                    Err(message) => {
                        let end = TurnOutcome::Failed { message };
                        let events = self.open.decoder.end_turn(end);
                        self.emit(events).await;
                    }
                }
            }
            Command::Steer { text } => {
                if let Err(e) = self.prompt(&text, &[]).await {
                    let text = format!("OpenCode did not take the message: {}", e.message);
                    self.notify(NoticeLevel::Warning, one_line(&text, 500))
                        .await;
                }
            }
            Command::Interrupt => {
                self.interrupt().await;
                self.stopping.get_or_insert(Stopping {
                    until: Instant::now() + self.patience,
                    again: Instant::now() + Duration::from_secs(1),
                });
            }
            Command::Answer { request, answer } => self.answer(&request, answer).await,
            Command::SetModel { model, effort } => {
                self.set_model(ModelChoice { model, effort }).await;
            }
            Command::Close => {}
        }
    }

    /// Returns the id OpenCode gives the message.
    async fn prompt(
        &mut self,
        text: &str,
        images: &[PathBuf],
    ) -> Result<Option<String>, CallError> {
        if !std::mem::replace(&mut self.open.named, true) {
            let name = json!({"title": one_line(text, 60)});
            let path = session_path(&self.open.root, "");
            if let Err(e) = self.call("PATCH", &path, Some(name)).await {
                tracing::debug!("could not name an OpenCode session: {e}");
            }
        }
        let files: Vec<Value> = images
            .iter()
            .map(|image| json!({"uri": format!("file://{}", encode(&image.display().to_string(), "/"))}))
            .collect();
        let path = session_path(&self.open.root, "/prompt");
        let body = json!({"text": text, "files": files});
        let answer = self.open.client.call("POST", &path, Some(&body)).await?;
        Ok(answer["data"]["id"].as_str().map(Into::into))
    }

    /// Stop the subagents too: they would otherwise go on and wake their parent.
    async fn interrupt(&mut self) {
        self.open.decoder.interrupt();
        for session in self.open.decoder.sessions() {
            let path = session_path(&session, "/interrupt");
            if let Err(e) = self.call("POST", &path, None).await {
                tracing::warn!("could not interrupt an OpenCode session: {e}");
            }
        }
        if let Some(stopping) = &mut self.stopping {
            stopping.again = Instant::now() + Duration::from_secs(1);
        }
    }

    async fn set_model(&mut self, asked: ModelChoice) {
        let before = self.risk();
        let default = self.open.catalog.default_model().map(String::from);
        let model = asked.model.clone().or(default);
        let mut warnings = vec![];
        let picked = choose(
            &self.open.catalog,
            model.as_deref(),
            asked.effort,
            &mut warnings,
        );
        if let Some((reference, effort)) = picked {
            let root = json!(self.open.root);
            match select_model(&self.open.client, &root, reference).await {
                Ok(()) => {
                    self.open.model = model;
                    let model = asked.model.clone();
                    self.open.using = Some(ModelChoice { model, effort });
                }
                Err(e) => {
                    warnings = vec![format!("OpenCode did not change the model: {e}")];
                    // Without an answer nobody knows whether it did.
                    if e.status.is_none() {
                        self.open.using = None;
                    }
                }
            }
        } else {
            let why = match model {
                Some(_) => "OpenCode names models as provider/model",
                None => "OpenCode does not say what its default model is",
            };
            warnings.push(format!("{why}, so the model stays the same."));
        }
        for warning in warnings {
            self.notify(NoticeLevel::Warning, warning).await;
        }
        if let Some(using) = self.open.using.clone().filter(|using| *using != asked) {
            self.emit(vec![Event::Refused { asked, using }]).await;
        }
        if self.risk() != before {
            self.warn_of_risk().await;
        }
    }

    async fn answer(&mut self, key: &str, answer: Answer) {
        let Some(request) = self.open.decoder.request(key).cloned() else {
            return tracing::debug!("ignored an answer to a request that is closed");
        };
        let session = &request.session;
        let result = match (&request.kind, &answer) {
            (Asked::Permission { always }, Answer::Allow { always: true }) => {
                self.allow_always(session, always).await;
                self.decide(session, key, "once", None).await
            }
            (Asked::Permission { .. }, Answer::Allow { .. }) => {
                self.decide(session, key, "once", None).await
            }
            (Asked::Permission { .. }, _) => {
                let why = refusal(&answer);
                self.decide(session, key, "reject", Some(&why)).await
            }
            (Asked::Form { fields }, Answer::Answers { answers }) => {
                let path = session_path(session, &format!("/form/{}/reply", encode(key, "")));
                let body = json!({"answer": form_answer(fields, answers)});
                match self.call("POST", &path, Some(body)).await {
                    // Left open, it would hold up the turn for good.
                    Err(e) if matches!(e.status, Some(400 | 422)) => {
                        let why = format!("The answer did not fit the form: {e}");
                        self.dismiss(session, key, &why).await
                    }
                    result => result,
                }
            }
            (Asked::Form { .. }, _) => self.dismiss(session, key, &refusal(&answer)).await,
        };
        // Normally an event closes the request. Not if it was settled some other way.
        if let Err(e) = result {
            let events = self.open.decoder.close_request(key);
            self.emit(events).await;
            if !matches!(e.status, Some(404 | 409)) {
                let text = format!("OpenCode did not take the answer: {e}");
                self.notify(NoticeLevel::Warning, one_line(&text, 500))
                    .await;
            }
        }
    }

    async fn decide(
        &self,
        session: &str,
        key: &str,
        decision: &str,
        message: Option<&str>,
    ) -> Result<(), CallError> {
        let mut body = json!({"decision": decision});
        if let Some(message) = message {
            body["message"] = json!(message);
        }
        let path = session_path(session, &format!("/permission/{}/reply", encode(key, "")));
        self.call("POST", &path, Some(body)).await
    }

    async fn dismiss(&self, session: &str, key: &str, why: &str) -> Result<(), CallError> {
        let form = format!("/form/{}?message={}", encode(key, ""), encode(why, ""));
        self.call("DELETE", &session_path(session, &form), None)
            .await
    }

    /// OpenCode's own "always" would hold for every later session in the project, so
    /// the rule goes on this one instead.
    async fn allow_always(&mut self, session: &str, always: &[Value]) {
        self.allowed.extend_from_slice(always);
        let mut sessions = vec![self.open.root.clone()];
        if session != self.open.root {
            sessions.push(session.into());
        }
        for session in sessions {
            if let Err(e) = self.set_rules(&session).await {
                // It only means that OpenCode asks again.
                tracing::warn!("could not change an OpenCode session's rules: {e}");
            }
        }
    }

    async fn set_rules(&self, session: &str) -> Result<(), CallError> {
        let agent = self.open.decoder.agent(session).unwrap_or(&self.open.agent);
        let rules = rules::session(
            &self.open.catalog.rules(agent),
            self.launch.spec.permission,
            &self.launch.mcp,
            &self.allowed,
        );
        let body = json!({"permissions": rules});
        let path = session_path(session, "");
        self.call("PATCH", &path, Some(body)).await
    }

    async fn on_event(&mut self, event: &Value) {
        let data = &event["data"];
        let kind = event["type"].as_str().unwrap_or_default();
        match kind {
            "permission.asked" => {
                let session = data["sessionID"].as_str().unwrap_or_default();
                let key = data["id"].as_str().unwrap_or_default();
                let full = self.launch.spec.permission == Permission::Full;
                let ours = self.open.decoder.knows(session);
                if full || !ours {
                    let (decision, why) = match ours {
                        true => ("once", None),
                        false => ("reject", Some(NOT_OURS)),
                    };
                    if let Err(e) = self.decide(session, key, decision, why).await {
                        tracing::warn!("could not settle an OpenCode permission: {e}");
                    }
                    return;
                }
            }
            "form.created" => {
                let form = &data["form"];
                let session = form["sessionID"].as_str().unwrap_or_default();
                if !self.open.decoder.knows(session) {
                    let key = form["id"].as_str().unwrap_or_default();
                    if let Err(e) = self.dismiss(session, key, NOT_OURS).await {
                        tracing::warn!("could not dismiss an OpenCode form: {e}");
                    }
                    return;
                }
            }
            _ => {}
        }
        let before = self.open.decoder.child_count();
        let events = self.open.decoder.decode(event);
        // A new subagent starts with its parent's rules, which can be looser than its
        // own agent's, and one continued from earlier with those of that time.
        if self.open.decoder.child_count() > before {
            let new = events.iter().find_map(|e| match e {
                Event::Subagent { key, .. } => Some(key.clone()),
                _ => None,
            });
            if let Some(child) = new
                && let Err(e) = self.set_rules(&child).await
            {
                tracing::warn!("could not set an OpenCode subagent's rules: {e}");
            }
        }
        self.emit(events).await;
        if self.open.decoder.is_unwanted() && kind == "session.execution.started" {
            self.interrupt().await;
        }
    }

    /// Events were missed. Read what became of the work that was running.
    async fn catch_up(&mut self) {
        tracing::warn!("lost OpenCode's event stream; reading the session again");
        if let Err(e) = self.try_catch_up().await {
            tracing::warn!("could not read an OpenCode session again: {e}");
        }
    }

    async fn try_catch_up(&mut self) -> Result<(), CallError> {
        let client = self.open.client.clone();
        let get = async |path: &str| {
            let answer = client.call("GET", path, None).await?;
            Ok::<Value, CallError>(answer["data"].clone())
        };
        let list = |value: Value| value.as_array().cloned().unwrap_or_default();
        let active = get("/api/session/active").await?;
        // The news that a run has started on the prompt may be among what was missed.
        self.open.decoder.accepted(None);
        for session in self.open.decoder.sessions() {
            let root = session == self.open.root;
            if root && !self.open.decoder.in_turn() {
                // It may have started a turn by itself.
                if active[&session].is_object() {
                    let events = self.open.decoder.begin_turn();
                    self.emit(events).await;
                }
                continue;
            }
            let path = |rest: &str| session_path(&session, rest);
            // The last page is enough: older messages were seen before.
            let messages = list(get(&path("/message?order=desc&limit=20")).await?);
            let messages: Vec<Value> = messages.into_iter().rev().collect();
            let events = self.open.decoder.replay(&session, &messages);
            self.emit(events).await;

            let asked = list(get(&path("/permission")).await?);
            let forms = list(get(&path("/form")).await?);
            let open: Vec<&Value> = asked.iter().chain(&forms).map(|r| &r["id"]).collect();
            for key in self.open.decoder.request_keys(&session) {
                if !open.iter().any(|id| **id == key) {
                    let events = self.open.decoder.close_request(&key);
                    self.emit(events).await;
                }
            }
            let asked = asked
                .into_iter()
                .map(|data| json!({"type": "permission.asked", "data": data}));
            let forms = forms
                .into_iter()
                .map(|form| json!({"type": "form.created", "data": {"form": form}}));
            for event in asked.chain(forms) {
                Box::pin(self.on_event(&event)).await;
            }
            if !active[&session].is_object() {
                let stored = get(&path("")).await?;
                let events = self.open.decoder.ended(&session, stored_outcome(&stored));
                self.emit(events).await;
            }
        }
        Ok(())
    }
}

fn failed(message: String) -> (TurnOutcome, Option<String>) {
    let error = Some(message.clone());
    (TurnOutcome::Failed { message }, error)
}

async fn next_command(
    early: &mut VecDeque<Command>,
    commands: &mut mpsc::Receiver<Command>,
) -> Option<Command> {
    match early.pop_front() {
        Some(command) => Some(command),
        None => commands.recv().await,
    }
}
