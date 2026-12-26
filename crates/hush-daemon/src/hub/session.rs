//! Harness sessions: opening them, and recording what they report.

use super::{Hub, Msg, Turn, caught};
use hush_core::{
    agent::*, event::Event, fleet::CoreSet, ids::*, prices, request::Request, time::Timestamp,
    transcript::*, usage::UsageRecord,
};
use hush_fleet::cores::{Jobserver, Scope, build_env};
use hush_harness::{self as harness, Command, HarnessError, Launch, ModelChoice, TurnOutcome};
use hush_protocol::Failure;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// A harness session and how its keys map to hush ids.
pub(super) struct Live {
    /// Distinguishes this session from earlier ones of the same agent, whose late
    /// messages must be ignored.
    session: u64,
    /// Makes usage keys unique across sessions, since a harness may start counting
    /// from the same key again.
    usage_prefix: String,
    /// `None` while opening.
    pub commands: Option<mpsc::Sender<Command>>,
    /// The prompt to send once open.
    pending: Option<Command>,
    /// What it was started with or last told to use.
    told: ModelChoice,
    pub turn: Option<Turn>,
    /// Stop was pressed, so the end of this turn must not start another.
    pub stopping: bool,
    items: HashMap<String, Slot>,
    pub requests: HashMap<String, RequestId>,
    pub subagents: HashMap<String, AgentId>,
    /// Review loop: what the reviewer decided this turn.
    pub verdict: Option<(bool, String)>,
    /// The agent's latest message of the current turn: what it "returns".
    last_text: Option<(String, String)>,
    pub last_active: Timestamp,
    /// The label its processes carry.
    pub scope: Scope,
    /// Its share of build slots, which can change while it runs.
    pub jobserver: Option<Jobserver>,
    /// The cores it is bound to, or was told to use.
    pub cores: Option<CoreSet>,
}

#[derive(Clone, Copy)]
pub(super) struct Slot {
    id: ItemId,
    agent: AgentId,
    turn: Option<Turn>,
    /// If a harness revises a finished message, keep any reactions it received.
    was_finished: bool,
    /// Bytes of streaming text so far.
    len: u64,
    at: Timestamp,
    /// Since when, by a clock that nobody sets. The time of day can jump, also backwards.
    since: Instant,
    /// A tool call that was seen running.
    ran: bool,
    /// What the user last said to it, if it asked.
    denied: bool,
    started_at: Option<Timestamp>,
    ended_at: Option<Timestamp>,
    /// Streaming, or a tool call that is running.
    open: bool,
}

impl Slot {
    /// The tool call is over. Some are reported again after that.
    fn end(&mut self) {
        if self.ran && !self.denied {
            self.ended_at
                .get_or_insert(self.at.plus(self.since.elapsed()));
        }
    }
}

impl Live {
    /// Take note that the open items of these agents end here. Give them to
    /// [`Hub::close_items`].
    pub fn unfinished(&mut self, of: impl Fn(&AgentId) -> bool) -> Vec<Slot> {
        let open = self.items.values_mut().filter(|i| i.open && of(&i.agent));
        let end = |slot: &mut Slot| {
            slot.open = false;
            slot.end();
            *slot
        };
        open.map(end).collect()
    }

    pub fn reply(&self) -> &str {
        self.last_text.as_ref().map_or("", |(_, text)| text.trim())
    }

    /// The harness's key for a request it opened.
    pub fn request_key(&self, id: RequestId) -> Option<&str> {
        self.requests
            .iter()
            .find(|(_, r)| **r == id)
            .map(|(k, _)| k.as_str())
    }
}

pub(super) fn choice(spec: &AgentSpec) -> ModelChoice {
    ModelChoice {
        model: spec.model.clone(),
        effort: spec.effort,
    }
}

/// How often streamed text is passed on. Two frames at 60 Hz: smooth to read, and a
/// fraction of the work of forwarding every token.
const DELTA_EVERY: Duration = Duration::from_millis(33);

impl Hub {
    /// Send a prompt to the agent's harness, opening a session first if needed.
    pub(super) fn prompt(&mut self, id: AgentId, turn: Turn, text: String, images: Vec<PathBuf>) {
        let command = Command::Prompt { text, images };
        if let Some(live) = self.live.get_mut(&id) {
            live.turn = Some(turn);
            live.stopping = false;
            live.last_text = None;
            live.verdict = None;
            live.last_active = Timestamp::now();
            match &live.commands {
                Some(commands) => {
                    if commands.try_send(command).is_err() {
                        self.session_lost(id, "The harness stopped responding.".into());
                    }
                }
                None => live.pending = Some(command),
            }
            return;
        }
        self.open(id, turn, command);
    }

    pub(super) fn open(&mut self, id: AgentId, turn: Turn, first: Command) {
        let kind = self.state.agents.get(&id).map(|a| a.spec.harness);
        if let Some(kind) = kind.filter(|k| self.config.updating.contains(k)) {
            let (level, label) = (NoticeLevel::Info, kind.label());
            let text = format!("Waiting for {label} to be updated.");
            self.add_item_to(id, Some(turn), ItemBody::Notice { level, text });
            return self.config.held.push((id, turn, first));
        }
        let cores = self.held(id, self.host.machine);
        let scope = Scope::agent(id);
        let slots = self.build_slots(cores.as_ref());
        let jobserver = self.host.jobserver.then(|| Jobserver::new(&scope, slots));
        let jobserver = jobserver.and_then(|made| {
            let failed = |error| tracing::warn!(%error, "agents share no build slots");
            made.map_err(failed).ok()
        });
        let mut launch = match self.launch(id) {
            Ok(launch) => launch,
            Err(why) => return self.turn_failed_to_start(id, turn, why),
        };
        launch.wrapper = self.host.scopes.wrapper(&scope, cores.as_ref());
        // Build tools on Linux count the cores they are bound to. A number given now would
        // outlast a claim made later.
        if jobserver.is_some() || !cfg!(target_os = "linux") {
            launch.env.extend(build_env(slots, jobserver.as_ref()));
        }
        let kind = launch.spec.harness;
        let Some(harness) = self.harnesses.get(&kind).cloned() else {
            return self.turn_failed_to_start(
                id,
                turn,
                format!("{} is not supported.", kind.label()),
            );
        };
        let told = choice(&launch.spec);
        self.next_session += 1;
        let session = self.next_session;
        self.live.insert(
            id,
            Live {
                session,
                usage_prefix: turn.id.to_string(),
                commands: None,
                pending: Some(first),
                told,
                turn: Some(turn),
                stopping: false,
                items: HashMap::new(),
                requests: HashMap::new(),
                subagents: HashMap::new(),
                verdict: None,
                last_text: None,
                last_active: Timestamp::now(),
                scope: scope.clone(),
                jobserver,
                cores,
            },
        );
        let inbox = self.inbox.clone();
        let running = self.sessions.clone();
        let scopes = self.host.scopes.clone();
        let before = self.ending.remove(&id);
        let task = self.tasks.spawn(async move {
            let _running = running;
            // Two processes must not work on one harness session.
            if let Some(before) = before {
                let _ = tokio::time::timeout(Duration::from_secs(15), before).await;
            }
            let opened = caught(tokio::spawn(async move { harness.open(launch).await })).await;
            let bug = |e: Failure| Err(HarnessError::Protocol(e.message));
            let (result, events) = match opened.unwrap_or_else(bug) {
                Ok(s) => (Ok(s.commands), Some(s.events)),
                Err(e) => (Err(e), None),
            };
            let _ = inbox.send(Msg::Opened {
                agent: id,
                session,
                result,
            });
            if let Some(events) = events {
                forward(events, inbox, id, session).await;
            }
            // Servers and builds the harness left running.
            if let Err(error) = scopes.kill(&scope).await {
                tracing::warn!(%error, "could not clean up after a session");
            }
        });
        self.ending.insert(id, task);
    }

    fn launch(&mut self, id: AgentId) -> Result<Launch, String> {
        let agent = self.agent(id).map_err(|e| e.message)?.clone();
        let project = self.state.threads[&agent.thread].project;
        self.trusted(project).map_err(|e| e.message)?;
        if !Path::new(&agent.cwd).is_dir() {
            // The harness would only say that something was not found.
            return Err(format!("The folder {} is gone.", agent.cwd));
        }
        let status = self
            .usable_harness(agent.spec.harness)
            .map_err(|e| e.message)?;
        let program = PathBuf::from(status.path.as_ref().expect("usable means it has a path"));
        let takes_mcp = status.capabilities.mcp;

        let scratch = self.scratch_dir(id);
        std::fs::create_dir_all(&scratch)
            .map_err(|e| format!("Could not create {}: {e}", scratch.display()))?;
        restrict(&scratch);

        let (tools, instructions) = self.offered_tools(id);
        let token = self.token_for(id);
        let mcp = (takes_mcp && !tools.is_empty()).then(|| harness::McpServer {
            name: "hush".into(),
            command: self.host.exe.display().to_string(),
            args: vec!["mcp".into()],
            env: vec![
                ("HUSH_SOCKET".into(), self.host.socket.display().to_string()),
                ("HUSH_AGENT_TOKEN".into(), token),
            ],
            trusted: true,
        });
        Ok(Launch {
            program,
            cwd: PathBuf::from(&agent.cwd),
            spec: agent.spec.clone(),
            resume: agent.session.clone(),
            instructions: Some(instructions).filter(|t| !t.is_empty()),
            mcp: mcp.into_iter().collect(),
            // Lets process accounting find commands that left the process tree.
            env: vec![("HUSH_AGENT_ID".into(), id.to_string())],
            wrapper: vec![],
            scratch,
            helper: self.host.exe.clone(),
        })
    }

    pub(super) fn opened(
        &mut self,
        id: AgentId,
        session: u64,
        result: Result<mpsc::Sender<Command>, HarnessError>,
    ) {
        let Some(live) = self.live.get_mut(&id).filter(|l| l.session == session) else {
            return; // Closed meanwhile. Dropping the sender ends the process.
        };
        match result {
            Ok(commands) => {
                let (first, stopping) = (live.pending.take(), live.stopping);
                live.commands = Some(commands.clone());
                // Chosen while it was starting. It goes first, to hold for the first prompt.
                if let Some(wanted) = self.state.agents.get(&id).map(|a| choice(&a.spec)) {
                    let _ = self.tell_choice(id, wanted);
                }
                if let Some(first) = first {
                    let _ = commands.try_send(first);
                }
                if stopping {
                    let _ = commands.try_send(Command::Interrupt);
                }
                if self.live[&id].cores != self.held(id, self.host.machine) {
                    // Claimed while it was starting.
                    self.hold(id, self.host.machine, |_| {});
                }
            }
            Err(error) => self.session_lost(id, error.to_string()),
        }
    }

    /// Have a session go on with another model or effort. One that is still starting is told
    /// once it is open. `false` if it takes no commands now.
    pub(super) fn tell_choice(&mut self, id: AgentId, wanted: ModelChoice) -> bool {
        let Some(live) = self.live.get_mut(&id).filter(|l| l.told != wanted) else {
            return true;
        };
        let Some(commands) = &live.commands else {
            return true;
        };
        let ModelChoice { model, effort } = wanted.clone();
        let sent = commands.try_send(Command::SetModel { model, effort });
        // A session that has ended is no obstacle: the next one starts with it.
        if matches!(sent, Err(mpsc::error::TrySendError::Full(_))) {
            return false;
        }
        live.told = wanted;
        true
    }

    /// End an idle session. The agent keeps its harness session id and resumes later.
    pub(super) fn close_session(&mut self, id: AgentId) {
        if let Some(commands) = self.forget_session(id).and_then(|l| l.commands) {
            let _ = commands.try_send(Command::Close);
        }
    }

    /// Take a session out of the state, with what ends with it: its subagents, and
    /// questions whose answers nobody could receive any more.
    fn forget_session(&mut self, id: AgentId) -> Option<Live> {
        let mut live = self.live.remove(&id)?;
        self.edit_agent(id, |a| a.process = None);
        self.close_items(live.unfinished(|_| true));
        for request in live.requests.values() {
            self.close_request(*request);
        }
        for sub in live.subagents.values() {
            if self.is_active(*sub) {
                self.set_status(*sub, AgentStatus::Interrupted);
            }
        }
        Some(live)
    }

    /// Close items that nobody will finish any more, with the text they have.
    pub(super) fn close_items(&mut self, open: Vec<Slot>) {
        let mut closed = vec![];
        for slot in open {
            let Some(thread) = self.state.agents.get(&slot.agent).map(|a| a.thread) else {
                continue;
            };
            let mut item = match self.store.item(thread, slot.id) {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(e) => return self.fail(e),
            };
            item.streaming = false;
            if let ItemBody::Tool(call) = &mut item.body
                && call.status == ToolStatus::Running
            {
                call.status = ToolStatus::Cancelled;
                item.ended_at = slot.ended_at;
            }
            closed.push(Event::Item { item });
        }
        self.commit(closed);
    }

    /// The session is over, perhaps without the harness closing its turn.
    pub(super) fn session_lost(&mut self, id: AgentId, why: String) {
        // Gone first: ending the turn may start the next one, which needs a new session.
        let Some(live) = self.forget_session(id) else {
            return;
        };
        if let Some(turn) = live.turn {
            let outcome = TurnOutcome::Failed { message: why };
            self.finish(id, turn, outcome, live.reply(), live.stopping);
        }
    }

    pub(super) fn harness_event(&mut self, id: AgentId, session: u64, event: harness::Event) {
        use harness::Event as E;
        let now = Timestamp::now();
        let Some(live) = self.live.get_mut(&id).filter(|l| l.session == session) else {
            return;
        };
        live.last_active = now;
        // Events of a subagent this session never announced belong to the agent itself.
        let owner = |live: &Live, key: &Option<String>| {
            key.as_ref()
                .and_then(|k| live.subagents.get(k))
                .copied()
                .unwrap_or(id)
        };

        match event {
            E::Ready { session, model } => self.edit_agent(id, |a| {
                a.session = session.or(a.session.take());
                a.model_in_use = model.or(a.model_in_use.take());
            }),
            E::Process { pid } => {
                let process =
                    harness::process::started(pid).map(|started| ProcessId { pid, started });
                self.edit_agent(id, |a| a.process = process);
            }
            E::Refused { asked, using } => {
                if live.told == asked {
                    live.told = using.clone();
                }
                // The user may have chosen something else meanwhile.
                let spec = self.state.agents.get(&id).map(|a| choice(&a.spec));
                if spec.is_some_and(|now| now == asked) {
                    self.edit_agent(id, |a| {
                        (a.spec.model, a.spec.effort) = (using.model, using.effort);
                    });
                }
            }
            E::TurnStarted => {
                if live.turn.is_none() {
                    live.turn = Some(Turn {
                        id: TurnId::new(),
                        reply_to: None,
                        watch: false,
                    });
                    live.last_text = None;
                }
                self.edit_agent(id, |a| {
                    a.status = AgentStatus::Working;
                    a.problem = None;
                });
            }
            E::Item {
                key,
                agent,
                mut body,
                streaming,
            } => {
                let owner = owner(live, &agent);
                if let ItemBody::Prompt { from, .. } = &mut body {
                    // A harness only shows prompts it wrote itself, to its subagents.
                    *from = Some(id);
                }
                let slot = live.items.entry(key.clone()).or_insert(Slot {
                    id: ItemId::new(),
                    agent: owner,
                    turn: live.turn,
                    was_finished: false,
                    len: 0,
                    at: now,
                    since: Instant::now(),
                    ran: false,
                    denied: false,
                    started_at: None,
                    ended_at: None,
                    open: false,
                });
                let revising = slot.was_finished;
                slot.was_finished |=
                    !streaming && matches!(body, ItemBody::Prompt { .. } | ItemBody::Text { .. });
                slot.open = streaming;
                if let ItemBody::Tool(call) = &body {
                    match call.status {
                        ToolStatus::Running => (slot.ran, slot.open) = (true, true),
                        ToolStatus::Declined => {}
                        _ => slot.end(),
                    }
                }
                slot.len = body.stream_text_mut().map_or(0, |t| t.len() as u64);
                let slot = *slot;
                if let (ItemBody::Text { text }, true) = (&body, owner == id) {
                    live.last_text = Some((key, text.clone()));
                }
                let activity = match &body {
                    ItemBody::Tool(t) if t.status == ToolStatus::Running => Some(t.title.clone()),
                    _ => None,
                };
                let Some(thread) = self.state.agents.get(&owner).map(|a| a.thread) else {
                    return;
                };
                let reactions = if revising {
                    match self.store.item(thread, slot.id) {
                        Ok(Some(item)) => item.reactions,
                        Ok(None) => return,
                        Err(e) => return self.fail(e),
                    }
                } else {
                    Vec::new()
                };
                let item = Item {
                    id: slot.id,
                    agent: owner,
                    thread,
                    turn: slot.turn.map(|t| t.id),
                    reply_to: slot.turn.and_then(|t| t.reply_to),
                    reactions,
                    at: slot.at,
                    started_at: slot.started_at,
                    ended_at: slot.ended_at,
                    streaming,
                    body,
                };
                self.commit(vec![Event::Item { item }]);
                if activity.is_some() {
                    self.edit_agent(owner, |a| a.activity = activity);
                }
            }
            E::Delta { key, text } => {
                let Some(slot) = live.items.get_mut(&key) else {
                    return;
                };
                let (item, offset, owner) = (slot.id, slot.len, slot.agent);
                slot.len += text.len() as u64;
                if let Some((k, so_far)) = &mut live.last_text
                    && *k == key
                {
                    so_far.push_str(&text);
                }
                let Some(thread) = self.state.agents.get(&owner).map(|a| a.thread) else {
                    return;
                };
                self.commit(vec![Event::ItemDelta {
                    item,
                    thread,
                    offset,
                    text,
                }]);
            }
            E::Subagent {
                key,
                parent,
                name,
                task,
                model,
                status,
            } => {
                let parent = owner(live, &parent);
                let turn = live.turn;
                match live.subagents.get(&key).copied() {
                    Some(sub) => self.edit_agent(sub, |a| {
                        a.status = status;
                        a.task = task.or(a.task.take());
                        a.model_in_use = model.or(a.model_in_use.take());
                        if !status.is_active() {
                            a.activity = None;
                        }
                    }),
                    None => {
                        let Some(sub) = self.native_agent(parent, name, task, model, status) else {
                            return;
                        };
                        if let Some(live) = self.live.get_mut(&id) {
                            live.subagents.insert(key, sub);
                        }
                        self.add_item_to(parent, turn, ItemBody::AgentStarted { agent: sub });
                    }
                }
            }
            E::Request {
                key,
                agent,
                call,
                body,
            } => {
                let owner = owner(live, &agent);
                let item = call
                    .and_then(|call| live.items.get(&call))
                    .map(|slot| slot.id);
                let request = RequestId::new();
                live.requests.insert(key, request);
                let Some(thread) = self.state.agents.get(&owner).map(|a| a.thread) else {
                    return;
                };
                let request = Request {
                    id: request,
                    agent: owner,
                    thread,
                    at: now,
                    item,
                    body,
                };
                self.open_request(request);
            }
            E::RequestClosed { key } => {
                if let Some(request) = live.requests.remove(&key) {
                    self.close_request(request);
                }
            }
            E::Usage {
                key,
                agent,
                model,
                tokens,
                cost,
                on_plan,
            } => {
                let owner = owner(live, &agent);
                let key = format!("{}/{key}", live.usage_prefix);
                let turn = live.turn.map(|t| t.id);
                let Some(a) = self.state.agents.get(&owner) else {
                    return;
                };
                let Some(t) = self.state.threads.get(&a.thread) else {
                    return;
                };
                let harness = a.spec.harness;
                let cost = cost.or_else(|| prices::estimate(harness, &model, &tokens));
                let record = UsageRecord {
                    key,
                    agent: owner,
                    thread: a.thread,
                    project: t.project,
                    machine: a.machine,
                    turn,
                    harness,
                    model,
                    tokens,
                    cost,
                    on_plan,
                    at: now,
                };
                // The store works out the total.
                self.commit(vec![Event::Usage {
                    record,
                    total: Default::default(),
                }]);
            }
            E::Context { agent, context } => {
                let owner = owner(live, &agent);
                self.edit_agent(owner, |a| a.context = Some(context));
            }
            E::Limits(plan) => {
                let Some(harness) = self.state.agents.get(&id).map(|a| a.spec.harness) else {
                    return;
                };
                self.set_limits(harness, plan);
            }
            E::TurnEnded(outcome) => self.turn_ended(id, outcome),
            E::Closed { error } => {
                self.session_lost(id, error.unwrap_or_else(|| "The harness exited.".into()));
            }
        }
    }

    pub(super) fn open_request(&mut self, request: Request) {
        let agent = request.agent;
        self.commit(vec![Event::RequestOpened { request }]);
        // It can come when the turn is already over. An agent made to wait then would never
        // be free again.
        if self.is_active(agent) {
            self.set_status(agent, AgentStatus::Waiting);
        }
    }

    /// The user answered what a tool call asked.
    pub(super) fn call_answered(&mut self, id: ItemId, allowed: bool) {
        let mut slots = self.live.values_mut().flat_map(|l| l.items.values_mut());
        let Some(slot) = slots.find(|s| s.id == id) else {
            return;
        };
        slot.denied = !allowed;
        let Some(agent) = self.state.agents.get(&slot.agent).filter(|_| allowed) else {
            return;
        };
        let mut item = match self.store.item(agent.thread, id) {
            Ok(Some(item)) => item,
            Ok(None) => return,
            Err(e) => return self.fail(e),
        };
        // It can be over already, for example because the turn was stopped.
        if matches!(&item.body, ItemBody::Tool(call) if call.status == ToolStatus::Running) {
            slot.started_at = Some(slot.at.plus(slot.since.elapsed()));
            item.started_at = slot.started_at;
            self.commit(vec![Event::Item { item }]);
        }
    }

    pub(super) fn close_request(&mut self, id: RequestId) {
        let Some(request) = self.state.requests.get(&id) else {
            return;
        };
        let (agent, thread) = (request.agent, request.thread);
        self.commit(vec![Event::RequestClosed {
            request: id,
            thread,
        }]);
        let waiting = self.state.requests.values().any(|r| r.agent == agent);
        if !waiting
            && self
                .state
                .agents
                .get(&agent)
                .is_some_and(|a| a.status == AgentStatus::Waiting)
        {
            self.set_status(agent, AgentStatus::Working);
        }
    }

    fn native_agent(
        &mut self,
        parent: AgentId,
        name: Option<String>,
        task: Option<String>,
        model: Option<String>,
        status: AgentStatus,
    ) -> Option<AgentId> {
        let above = self.state.agents.get(&parent)?.clone();
        let now = Timestamp::now();
        let agent = Agent {
            id: AgentId::new(),
            parent: Some(parent),
            origin: AgentOrigin::Native,
            persona: self.new_persona(above.thread),
            role: name.unwrap_or_else(|| "Subagent".into()),
            task,
            status,
            activity: None,
            model_in_use: model,
            session: None,
            process: None,
            context: None,
            problem: None,
            queued: vec![],
            created_at: now,
            updated_at: now,
            ..above
        };
        let id = agent.id;
        self.commit(vec![Event::Agent { agent }]);
        Some(id)
    }
}

/// Pass a session's events to the hub, joining bursts of streamed text.
async fn forward(
    mut events: mpsc::Receiver<harness::Event>,
    inbox: mpsc::UnboundedSender<Msg>,
    agent: AgentId,
    session: u64,
) {
    use harness::Event as E;
    let send = |event| {
        inbox
            .send(Msg::Harness {
                agent,
                session,
                event,
            })
            .is_ok()
    };
    let mut held: Option<(String, String)> = None;
    let mut due = tokio::time::Instant::now();
    loop {
        let next = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(due), if held.is_some() => None,
            event = events.recv() => match event {
                Some(event) => Some(event),
                None => break,
            },
        };
        match (next, &mut held) {
            (Some(E::Delta { key, text }), Some((k, so_far))) if *k == key => {
                so_far.push_str(&text);
                continue;
            }
            (Some(E::Delta { key, text }), None) => {
                held = Some((key, text));
                due = tokio::time::Instant::now() + DELTA_EVERY;
                continue;
            }
            (next, _) => {
                // Anything else must not overtake the text before it.
                if let Some((key, text)) = held.take()
                    && !send(E::Delta { key, text })
                {
                    return;
                }
                match next {
                    Some(E::Delta { key, text }) => {
                        held = Some((key, text));
                        due = tokio::time::Instant::now() + DELTA_EVERY;
                    }
                    Some(event) => {
                        if !send(event) {
                            return;
                        }
                    }
                    None => {}
                }
            }
        }
    }
    if let Some((key, text)) = held {
        send(E::Delta { key, text });
    }
    // An adapter that panicked never said `Closed`. The hub ignores a second one.
    send(E::Closed {
        error: Some("The harness adapter stopped.".into()),
    });
}

/// Only the user may read an agent's scratch files: they can hold its hush token.
fn restrict(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(error) = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)) {
        tracing::warn!(%error, "could not restrict {}", dir.display());
    }
}
