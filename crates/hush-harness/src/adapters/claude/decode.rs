//! Claude Code's stream-json protocol, turned into [`Event`]s. No I/O.

use super::{limits, tools, usage::Ledger};
use crate::{Event, Launch, ModelChoice, PlanLimits, TurnOutcome, approval, prompt::one_line};
use hush_core::{
    agent::AgentStatus,
    request::{Answer, Choice, Question, RequestBody},
    transcript::{ItemBody, NoticeLevel, ToolClass, ToolStatus},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

/// Prefixes of our own request ids, which say what a reply answers.
pub const INITIALIZE: &str = "initialize";
pub const INTERRUPT: &str = "interrupt";
pub const SETTING: &str = "setting";

pub struct Decoder {
    pub read: Option<approval::Read>,
    cwd: PathBuf,
    /// Servers attached by hush, and whether their tools may run without asking.
    attached: Vec<(String, bool)>,
    session: Option<String>,
    model: Option<String>,

    /// A turn is open towards the daemon.
    turn: bool,
    /// The harness is running a turn. Differs from `turn` just after a prompt was
    /// sent, and between two harness turns that hush joins into one.
    busy: bool,
    /// Messages sent whose processing no result has confirmed.
    waiting: Vec<String>,
    /// The request to interrupt this turn. An answer to an earlier one can come late.
    interrupting: Option<Value>,
    /// The harness said something in this turn.
    spoke: bool,
    limit_reached: bool,
    /// Kind and text of an API error the harness reported as a message.
    failure: Option<(String, String)>,
    /// Why the process is about to exit.
    fatal: Option<String>,

    /// The message each agent is writing; `None` is the main loop.
    writing: HashMap<Option<String>, Message>,
    /// Items still streaming or running, in order.
    open: Vec<Open>,
    requests: Vec<Pending>,
    agents: Vec<Subagent>,
    /// `Agent` calls and the agent that made them, to find a subagent's parent.
    spawns: HashMap<String, Option<String>>,

    replies: Vec<Value>,
    /// What the session was started with, or Claude has accepted since.
    using: ModelChoice,
    changes: VecDeque<Change>,
    ledger: Ledger,
    account: Option<String>,
    plan: Option<String>,
    last_limits: Option<PlanLimits>,
}

/// A choice of model and effort that Claude has not answered in full.
struct Change {
    asked: ModelChoice,
    /// The requests still open.
    model: Option<String>,
    effort: Option<String>,
    refused: bool,
}

#[derive(Default)]
struct Message {
    id: String,
    model: String,
    blocks: Vec<Block>,
}

struct Block {
    key: String,
    reasoning: bool,
    /// Position in the message, for streamed blocks.
    index: Option<u64>,
    /// The complete block has arrived.
    complete: bool,
}

struct Open {
    key: String,
    agent: Option<String>,
    body: ItemBody,
}

struct Pending {
    key: String,
    agent: Option<String>,
    call: Value,
    input: Value,
    question: bool,
    /// What the harness needs to hear to stop asking.
    always: Vec<Value>,
}

struct Subagent {
    key: String,
    /// The call that started it.
    call: Option<String>,
    parent: Option<String>,
    name: Option<String>,
    task: Option<String>,
    model: Option<String>,
    status: AgentStatus,
    /// Outlives the turn that started it.
    background: bool,
}

impl Decoder {
    pub fn new(launch: &Launch) -> Self {
        let attached = launch.mcp.iter();
        Self {
            read: None,
            cwd: launch.cwd.clone(),
            attached: attached.map(|s| (tool_name(&s.name), s.trusted)).collect(),
            session: launch.resume.clone(),
            model: None,
            turn: false,
            busy: false,
            waiting: vec![],
            interrupting: None,
            spoke: false,
            limit_reached: false,
            failure: None,
            fatal: None,
            writing: HashMap::new(),
            open: vec![],
            requests: vec![],
            agents: vec![],
            spawns: HashMap::new(),
            replies: vec![],
            using: ModelChoice {
                model: launch.spec.model.clone(),
                effort: launch.spec.effort,
            },
            changes: VecDeque::new(),
            ledger: Ledger::new(launch.resume.is_some()),
            account: None,
            plan: None,
            last_limits: None,
        }
    }

    pub fn in_turn(&self) -> bool {
        self.turn
    }

    /// Messages for the harness that decoding or answering gave rise to.
    pub fn take_replies(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.replies)
    }

    /// A user message with this uuid goes to the harness now.
    pub fn sent(&mut self, uuid: &str) -> Vec<Event> {
        self.waiting.push(uuid.to_string());
        self.start_turn()
    }

    /// The turn is being interrupted, so however it ends, that is the outcome.
    pub fn interrupt(&mut self, request: &Value) {
        self.interrupting = self.turn.then(|| request["request_id"].clone());
    }

    /// The requests with these ids, one for the model and one for the effort, go to the
    /// harness now.
    pub fn choosing(&mut self, asked: ModelChoice, [model, effort]: [String; 2]) {
        self.changes.push_back(Change {
            asked,
            model: Some(model),
            effort: Some(effort),
            refused: false,
        });
    }

    pub fn decode(&mut self, line: &Value) -> Vec<Event> {
        match (line["type"].as_str(), line["subtype"].as_str()) {
            (Some("system"), Some(subtype)) => self.system(subtype, line),
            (Some("stream_event"), _) => self.stream(&line["event"]),
            (Some("assistant"), _) => self.assistant(line),
            (Some("user"), _) => self.user(line),
            (Some("result"), _) => self.result(line),
            (Some("rate_limit_event"), _) => self.rate_limit(&line["rate_limit_info"]),
            (Some("command_lifecycle"), _) => self.lifecycle(line),
            (Some("control_request"), _) => self.control_request(line),
            (Some("control_response"), _) => self.control_response(&line["response"]),
            (Some("control_cancel_request"), _) => {
                self.close_requests(|r| line["request_id"] == r.key.as_str())
            }
            (kind, subtype) => {
                tracing::debug!(kind, subtype, "skipped a message");
                vec![]
            }
        }
    }

    // --- Turns -----------------------------------------------------------------

    fn start_turn(&mut self) -> Vec<Event> {
        if self.turn {
            return vec![];
        }
        self.turn = true;
        self.spoke = false;
        self.failure = None;
        self.limit_reached = false;
        vec![Event::TurnStarted]
    }

    /// The one place where a turn ends, whatever the reason.
    fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        let done = match outcome {
            TurnOutcome::Completed => AgentStatus::Done,
            _ => AgentStatus::Stopped,
        };
        let mut events = self.end_agents(|a| !a.background, done);
        let at_work: Vec<String> = self.agents_at_work().map(Into::into).collect();
        let over = |agent: &Option<String>| agent.as_ref().is_none_or(|a| !at_work.contains(a));
        events.extend(self.close_items(|o| over(&o.agent)));
        events.extend(self.close_requests(|r| over(&r.agent)));
        if self.turn {
            events.push(Event::TurnEnded(outcome));
        }
        self.turn = false;
        self.interrupting = None;
        self.waiting.clear();
        events
    }

    /// The process is gone. `error` says why, unless hush ended it.
    pub fn finish(mut self, error: Option<String>) -> Vec<Event> {
        let error = self.fatal.take().or(error);
        let mut events = self.end_agents(|_| true, AgentStatus::Stopped);
        let outcome = match &error {
            Some(message) if self.interrupting.is_none() => TurnOutcome::Failed {
                message: message.clone(),
            },
            _ => TurnOutcome::Interrupted,
        };
        events.extend(self.end_turn(outcome));
        events.push(Event::Closed { error });
        events
    }

    fn close_items(&mut self, over: impl Fn(&Open) -> bool) -> Vec<Event> {
        let (closed, open) = std::mem::take(&mut self.open).into_iter().partition(over);
        self.open = open;
        let closed: Vec<Open> = closed;
        let close = |mut open: Open| {
            if let ItemBody::Tool(call) = &mut open.body {
                call.status = ToolStatus::Cancelled;
            }
            item(open.key, open.agent, open.body, false)
        };
        closed.into_iter().map(close).collect()
    }

    fn close_requests(&mut self, over: impl Fn(&Pending) -> bool) -> Vec<Event> {
        let (closed, open): (Vec<_>, _) = std::mem::take(&mut self.requests)
            .into_iter()
            .partition(over);
        self.requests = open;
        let close = |r: Pending| Event::RequestClosed { key: r.key };
        closed.into_iter().map(close).collect()
    }

    /// Progress of one user message. Undocumented, so nothing depends on it alone.
    fn lifecycle(&mut self, line: &Value) -> Vec<Event> {
        let ours = |uuid: &String| line["command_uuid"] == uuid.as_str();
        match line["state"].as_str() {
            Some("started") if self.waiting.iter().any(ours) => self.busy = true,
            Some("completed" | "cancelled") => {
                self.waiting.retain(|uuid| !ours(uuid));
                if self.turn && !self.busy && self.waiting.is_empty() {
                    let outcome = if self.interrupting.is_some() || line["state"] == "cancelled" {
                        TurnOutcome::Interrupted
                    } else {
                        TurnOutcome::Completed
                    };
                    return self.end_turn(outcome);
                }
            }
            _ => {}
        }
        vec![]
    }

    fn result(&mut self, line: &Value) -> Vec<Event> {
        self.busy = false;
        let agents = &self.agents;
        let at_work = |key: &str| agents.iter().any(|a| a.key == key && a.status.is_active());
        let mut events = self.ledger.settle(line, at_work);

        let text = line["result"].as_str().unwrap_or_default();
        if line["startup_failure_reason"].is_string() {
            self.fatal = Some(failure_text(line));
        }
        if !self.turn {
            return events;
        }
        let answered = line["user_message_uuids"].as_array();
        if let Some(uuids) = answered {
            self.waiting
                .retain(|w| !uuids.iter().any(|u| u == w.as_str()));
        }
        let outcome = self.outcome(line);
        // A message can reach the harness too late for the turn it was meant for, or
        // while the harness runs a turn of its own. It is answered next, and the
        // daemon was promised that its turn covers the message.
        let own = line["origin"].is_object();
        let goes_on = match &outcome {
            TurnOutcome::Completed => own || answered.is_some(),
            _ => own && self.interrupting.is_none(),
        };
        if goes_on && !self.waiting.is_empty() {
            if let TurnOutcome::Failed { message } | TurnOutcome::LimitReached { message } = outcome
            {
                events.push(notice(line, None, NoticeLevel::Warning, message));
            }
            return events;
        }
        if outcome == TurnOutcome::Completed {
            // Local commands such as `/compact` answer only here.
            if !self.spoke && !text.is_empty() {
                let body = ItemBody::Text { text: text.into() };
                events.push(item(frame_key(line, "result"), None, body, false));
            }
            if let Some((_, message)) = self.failure.take() {
                events.push(notice(line, None, NoticeLevel::Warning, message));
            }
        }
        events.extend(self.end_turn(outcome));
        events
    }

    fn outcome(&mut self, line: &Value) -> TurnOutcome {
        let aborted = line["terminal_reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("aborted"));
        if self.interrupting.is_some() || aborted {
            return TurnOutcome::Interrupted;
        }
        if line["is_error"] != true {
            return TurnOutcome::Completed;
        }
        let (kind, message) = self.failure.take().unwrap_or_default();
        let message = match message.is_empty() {
            true => failure_text(line),
            false => message,
        };
        match kind.as_str() {
            "authentication_failed" => TurnOutcome::Failed {
                message: format!("{message} (run `claude auth login` in a terminal)"),
            },
            "rate_limit" => TurnOutcome::LimitReached { message },
            _ if self.limit_reached || line["api_error_status"] == 429 => {
                TurnOutcome::LimitReached { message }
            }
            _ => TurnOutcome::Failed { message },
        }
    }

    // --- System messages ---------------------------------------------------------

    fn system(&mut self, subtype: &str, line: &Value) -> Vec<Event> {
        match subtype {
            "init" => self.init(line),
            "task_started" => self.task_started(line),
            "task_updated" => {
                let patch = &line["patch"];
                if patch["is_backgrounded"] == true
                    && let Some(agent) = self.agent_mut(&line["task_id"])
                {
                    agent.background = true;
                }
                self.task_status(line, &patch["status"])
            }
            "task_notification" => self.task_status(line, &line["status"]),
            "background_tasks_changed" => {
                let Some(tasks) = line["tasks"].as_array() else {
                    return vec![];
                };
                let listed = |a: &Subagent| tasks.iter().any(|t| t["task_id"] == a.key.as_str());
                self.end_agents(|a| a.background && !listed(a), AgentStatus::Stopped)
            }
            "compact_boundary" => {
                let text = "Earlier conversation was summarised to free context".into();
                vec![notice(line, None, NoticeLevel::Info, text)]
            }
            _ => vec![],
        }
    }

    /// Sent at the start of every turn, not only of the session.
    fn init(&mut self, line: &Value) -> Vec<Event> {
        let mut events = vec![];
        self.busy = true;
        if let Some(cwd) = line["cwd"].as_str() {
            self.cwd = cwd.into();
        }
        if line["apiKeySource"].as_str().is_some_and(|s| s != "none") {
            self.ledger.on_plan = Some(false);
        }
        let (session, model) = (string(&line["session_id"]), string(&line["model"]));
        if (&session, &model) != (&self.session, &self.model) {
            self.session = session.clone();
            self.model = model.clone();
            events.push(Event::Ready { session, model });
        }
        // Without a prompt from hush, a background subagent's end started it.
        events.extend(self.start_turn());

        let servers = line["mcp_servers"].as_array().into_iter().flatten();
        for server in servers.filter(|s| s["status"] == "failed") {
            let name = server["name"].as_str().unwrap_or_default();
            let before = self.attached.len();
            // Forgetting it keeps this from repeating every turn.
            self.attached
                .retain(|(attached, _)| *attached != tool_name(name));
            if self.attached.len() < before {
                let text = format!("The MCP server {name} did not start");
                events.push(notice(server, None, NoticeLevel::Warning, text));
            }
        }
        events
    }

    fn rate_limit(&mut self, info: &Value) -> Vec<Event> {
        self.limit_reached = info["status"] == "rejected" && info["isUsingOverage"] != true;
        if info["isUsingOverage"] == true {
            self.ledger.on_plan = Some(false);
        }
        let limits = PlanLimits {
            account: self.account.clone(),
            plan: self.plan.clone(),
            windows: limits::from_event(info),
            credits: vec![],
        };
        if limits.windows.is_empty() || self.last_limits.as_ref() == Some(&limits) {
            return vec![];
        }
        self.last_limits = Some(limits.clone());
        vec![Event::Limits(limits)]
    }

    // --- Messages ----------------------------------------------------------------

    /// Raw API events. Only the main loop has them.
    fn stream(&mut self, event: &Value) -> Vec<Event> {
        let index = event["index"].as_u64();
        match event["type"].as_str() {
            Some("message_start") => {
                self.busy = true;
                let mut events = self.start_turn();
                // A retried request abandons what it had written.
                let text = |o: &Open| o.agent.is_none() && !matches!(o.body, ItemBody::Tool(_));
                events.extend(self.close_items(text));
                let message = Message {
                    id: string(&event["message"]["id"]).unwrap_or_default(),
                    model: string(&event["message"]["model"]).unwrap_or_default(),
                    blocks: vec![],
                };
                self.writing.insert(None, message);
                events
            }
            Some("content_block_start") => {
                let block = &event["content_block"];
                match block["type"].as_str() {
                    Some(kind @ ("text" | "thinking")) => {
                        let message = self.writing.entry(None).or_default();
                        message.add(kind == "thinking", index);
                        let text = block[kind].as_str().unwrap_or_default().to_string();
                        self.append(index, &text)
                    }
                    Some("tool_use") => self.tool_use(None, block, &Value::Null),
                    _ => vec![],
                }
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                let text = delta["text"].as_str().or(delta["thinking"].as_str());
                self.append(index, text.unwrap_or_default())
            }
            Some("content_block_stop") => {
                let key = self.block_key(index).unwrap_or_default();
                self.close_items(|o| o.key == key && !matches!(o.body, ItemBody::Tool(_)))
            }
            Some("message_delta") => {
                let message = self.writing.entry(None).or_default();
                let (id, model) = (message.id.clone(), message.model.clone());
                self.ledger.request(None, &id, &model, &event["usage"])
            }
            _ => vec![],
        }
    }

    fn block_key(&self, index: Option<u64>) -> Option<String> {
        let blocks = &self.writing.get(&None)?.blocks;
        let block = blocks
            .iter()
            .find(|b| b.index == index && index.is_some())?;
        Some(block.key.clone())
    }

    /// Items appear with their first text: thinking blocks usually have none.
    fn append(&mut self, index: Option<u64>, text: &str) -> Vec<Event> {
        let (Some(key), false) = (self.block_key(index), text.is_empty()) else {
            return vec![];
        };
        self.spoke = true;
        if let Some(open) = self.open.iter_mut().find(|o| o.key == key) {
            if let Some(so_far) = open.body.stream_text_mut() {
                so_far.push_str(text);
            }
            let text = text.into();
            return vec![Event::Delta { key, text }];
        }
        let blocks = &self.writing[&None].blocks;
        let block = blocks.iter().find(|b| b.key == key);
        if block.is_none_or(|b| b.complete) {
            return vec![];
        }
        let body = prose(block.is_some_and(|b| b.reasoning), text);
        self.open.push(Open {
            key: key.clone(),
            agent: None,
            body: body.clone(),
        });
        vec![item(key, None, body, true)]
    }

    /// One finished block, sometimes before its `content_block_stop`.
    fn assistant(&mut self, line: &Value) -> Vec<Event> {
        let message = &line["message"];
        let blocks = message["content"].as_array().into_iter().flatten();
        let model = message["model"].as_str().unwrap_or_default();
        let main = line["parent_tool_use_id"].is_null();
        if let Some(kind) = line["error"].as_str().filter(|_| main) {
            // The result may repeat it; it is shown once, as the turn's outcome.
            let text = tools::plain(&message["content"]);
            self.failure = Some((kind.to_string(), text));
            return vec![];
        }
        let (agent, mut events) = self.agent_of(line);
        if agent.is_none() {
            events.extend(self.start_turn());
        }
        let id = message["id"].as_str().unwrap_or_default();
        let writing = self.writing.entry(agent.clone()).or_default();
        if writing.id != id {
            *writing = Message {
                id: id.into(),
                model: model.into(),
                blocks: vec![],
            };
        }
        for block in blocks {
            match block["type"].as_str() {
                Some(kind @ ("text" | "thinking")) => {
                    let text = block[kind].as_str().unwrap_or_default();
                    let writing = self.writing.entry(agent.clone()).or_default();
                    let key = writing.complete(kind == "thinking");
                    if text.is_empty() {
                        events.extend(self.close_items(|o| o.key == key));
                    } else {
                        self.open.retain(|o| o.key != key);
                        self.spoke |= agent.is_none();
                        let body = prose(kind == "thinking", text);
                        events.push(item(key, agent.clone(), body, false));
                    }
                }
                Some("tool_use") => {
                    events.extend(self.tool_use(agent.as_deref(), block, &block["input"]));
                }
                _ => {}
            }
        }
        if let Some(key) = &agent
            && model != "<synthetic>"
        {
            events.extend(self.agent_model(key, model));
            let usage = self.ledger.request(Some(key), id, model, &message["usage"]);
            events.extend(usage);
        }
        events
    }

    fn tool_use(&mut self, agent: Option<&str>, block: &Value, input: &Value) -> Vec<Event> {
        let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
            return vec![];
        };
        let agent = agent.map(String::from);
        let call = tools::start(id, name, input, &self.cwd);
        if call.class == ToolClass::Agent {
            self.spawns.insert(id.into(), agent.clone());
        }
        self.spoke |= agent.is_none();
        let body = ItemBody::Tool(call);
        match self.open.iter_mut().find(|o| o.key == id) {
            Some(open) => open.body = body.clone(),
            None => self.open.push(Open {
                key: id.into(),
                agent: agent.clone(),
                body: body.clone(),
            }),
        }
        vec![item(id.into(), agent, body, false)]
    }

    /// Tool results, and the prompts subagents are given.
    fn user(&mut self, line: &Value) -> Vec<Event> {
        let (agent, mut events) = self.agent_of(line);
        let blocks = line["message"]["content"].as_array().into_iter().flatten();
        for block in blocks {
            match (block["type"].as_str(), &agent) {
                (Some("tool_result"), _) => events.extend(self.tool_result(block, line)),
                (Some("text"), Some(_)) => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if !text.is_empty() && !text.starts_with("[Request interrupted") {
                        let body = ItemBody::Prompt {
                            text: text.into(),
                            from: None,
                            images: vec![],
                        };
                        events.push(item(frame_key(line, "prompt"), agent.clone(), body, false));
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn tool_result(&mut self, block: &Value, line: &Value) -> Vec<Event> {
        let id = block["tool_use_id"].as_str().unwrap_or_default();
        let Some(at) = self.open.iter().position(|o| o.key == id) else {
            return vec![];
        };
        let mut open = self.open.remove(at);
        let result = &line["tool_use_result"];
        let metas = line["tool_result_meta"].as_array().into_iter().flatten();
        let meta = metas.into_iter().find(|m| m["id"] == id);
        let mut status = AgentStatus::Done;
        if let ItemBody::Tool(call) = &mut open.body {
            tools::finish(call, block, result, meta.unwrap_or(&Value::Null));
            status = match call.status {
                ToolStatus::Ok => AgentStatus::Done,
                ToolStatus::Failed => AgentStatus::Failed,
                _ => AgentStatus::Stopped,
            };
        }
        let mut events = vec![];
        let started_by_this = |a: &Subagent| a.call.as_deref() == Some(id);
        if result["status"] == "async_launched" {
            let agents = self.agents.iter_mut().filter(|a| started_by_this(a));
            agents.for_each(|a| a.background = true);
        } else {
            events = self.end_agents(|a| started_by_this(a) && !a.background, status);
        }
        events.push(item(open.key, open.agent, open.body, false));
        events
    }

    // --- Subagents -----------------------------------------------------------------

    fn agents_at_work(&self) -> impl Iterator<Item = &str> {
        let at_work = self.agents.iter().filter(|a| a.status.is_active());
        at_work.map(|a| a.key.as_str())
    }

    fn agent_mut(&mut self, key: &Value) -> Option<&mut Subagent> {
        self.agents.iter_mut().find(|a| *key == a.key.as_str())
    }

    /// Whose frame this is. Announces a subagent whose start was not reported, such
    /// as a skill that runs in its own context.
    fn agent_of(&mut self, line: &Value) -> (Option<String>, Vec<Event>) {
        let Some(call) = line["parent_tool_use_id"].as_str() else {
            return (None, vec![]);
        };
        let known = |a: &&Subagent| match line["agent_id"].as_str() {
            Some(id) => a.key == id,
            None => a.call.as_deref() == Some(call),
        };
        if let Some(agent) = self.agents.iter().find(known) {
            return (Some(agent.key.clone()), vec![]);
        }
        let key = line["agent_id"].as_str().unwrap_or(call).to_string();
        let task = string(&line["task_description"]);
        let events = self.announce(&key, Some(call), string(&line["subagent_type"]), task);
        (Some(key), events)
    }

    fn announce(
        &mut self,
        key: &str,
        call: Option<&str>,
        name: Option<String>,
        task: Option<String>,
    ) -> Vec<Event> {
        let agent = Subagent {
            key: key.into(),
            call: call.map(Into::into),
            parent: call.and_then(|c| self.spawns.get(c).cloned().flatten()),
            name,
            task: task.map(|t| one_line(&t, 200)),
            model: None,
            status: AgentStatus::Working,
            background: false,
        };
        let event = agent.event();
        self.agents.push(agent);
        vec![event]
    }

    fn task_started(&mut self, line: &Value) -> Vec<Event> {
        // Long shell commands are tasks too.
        let is_agent = line["task_type"] == "local_agent" || line["subagent_type"].is_string();
        let Some(key) = line["task_id"].as_str().filter(|_| is_agent) else {
            return vec![];
        };
        let background = line["is_backgrounded"] == true;
        if let Some(agent) = self.agent_mut(&line["task_id"]) {
            agent.background = background;
            if agent.status.is_active() {
                return vec![];
            }
            // A finished subagent was sent another message.
            agent.status = AgentStatus::Working;
            return vec![agent.event()];
        }
        let task = string(&line["description"]);
        let call = line["tool_use_id"].as_str();
        let events = self.announce(key, call, string(&line["subagent_type"]), task);
        if let Some(agent) = self.agents.last_mut() {
            agent.background = background;
        }
        events
    }

    fn task_status(&mut self, line: &Value, status: &Value) -> Vec<Event> {
        let status = match status.as_str() {
            Some("completed") => AgentStatus::Done,
            Some("failed") => AgentStatus::Failed,
            Some("killed" | "stopped") => AgentStatus::Stopped,
            _ => return vec![],
        };
        let Some(agent) = self.agent_mut(&line["task_id"]) else {
            return vec![];
        };
        let key = agent.key.clone();
        if !agent.status.is_active() && agent.status != status {
            agent.status = status;
            return vec![agent.event()];
        }
        self.end_agents(|a| a.key == key, status)
    }

    fn agent_model(&mut self, key: &str, model: &str) -> Vec<Event> {
        match self.agents.iter_mut().find(|a| a.key == key) {
            Some(agent) if agent.model.as_deref() != Some(model) => {
                agent.model = Some(model.into());
                vec![agent.event()]
            }
            _ => vec![],
        }
    }

    fn end_agents(&mut self, which: impl Fn(&Subagent) -> bool, status: AgentStatus) -> Vec<Event> {
        let mut ended = vec![];
        let mut events = vec![];
        for agent in &mut self.agents {
            if agent.status.is_active() && which(agent) {
                agent.status = status;
                ended.push(agent.key.clone());
                events.push(agent.event());
            }
        }
        let theirs = |agent: &Option<String>| agent.as_ref().is_some_and(|a| ended.contains(a));
        let mut closed = self.close_items(|o| theirs(&o.agent));
        closed.extend(self.close_requests(|r| theirs(&r.agent)));
        closed.append(&mut events);
        closed
    }

    // --- Control protocol ------------------------------------------------------------

    fn control_response(&mut self, response: &Value) -> Vec<Event> {
        let id = response["request_id"].as_str().unwrap_or_default();
        let body = &response["response"];
        if id.starts_with(INITIALIZE) {
            // Holds an email address: never log it.
            let account = &body["account"];
            self.account = limits::account_key(account);
            self.plan = limits::plan_name(&account["subscriptionType"]);
            if self.plan.is_some() {
                self.ledger.on_plan = Some(true);
            }
            // The id is known with the first prompt; there is nothing to resume before.
            return vec![Event::Ready {
                session: self.session.clone(),
                model: None,
            }];
        }
        if self.interrupting.as_ref() == Some(&response["request_id"]) && !self.busy {
            // It was idle or had not begun on the prompt, so no result will follow.
            return self.end_turn(TurnOutcome::Interrupted);
        }
        if !id.starts_with(SETTING) {
            return vec![];
        }
        let mut events = vec![];
        let refused = response["subtype"] == "error";
        if refused {
            let error = response["error"].as_str().unwrap_or("Setting rejected");
            let source = json!({ "uuid": id });
            events.push(notice(&source, None, NoticeLevel::Warning, error.into()));
        }
        events.extend(self.chosen(id, refused));
        events
    }

    /// Returns the news for the daemon if this was the last answer to a refused choice.
    fn chosen(&mut self, id: &str, refused: bool) -> Option<Event> {
        let is_open = |part: &Option<String>| part.as_deref() == Some(id);
        let mut changes = self.changes.iter_mut();
        let at = changes.position(|c| is_open(&c.model) || is_open(&c.effort))?;
        let change = &mut self.changes[at];
        change.refused |= refused;
        if is_open(&change.model) {
            change.model = None;
            if !refused {
                self.using.model = change.asked.model.clone();
            }
        } else {
            change.effort = None;
            if !refused {
                self.using.effort = change.asked.effort;
            }
        }
        if change.model.is_some() || change.effort.is_some() {
            return None;
        }
        let change = self.changes.remove(at)?;
        change.refused.then(|| Event::Refused {
            asked: change.asked,
            using: self.using.clone(),
        })
    }

    fn control_request(&mut self, line: &Value) -> Vec<Event> {
        let request = &line["request"];
        let Some(key) = line["request_id"].as_str() else {
            return vec![];
        };
        let Some(tool) = request["tool_name"]
            .as_str()
            .filter(|_| request["subtype"] == "can_use_tool")
        else {
            self.replies
                .push(json!({"type": "control_response", "response": {
                    "subtype": "error",
                    "request_id": key,
                    "error": "hush does not support this request",
                }}));
            return vec![];
        };
        let input = &request["input"];
        let asking = request["agent_id"].as_str();
        let agent = self.agents.iter().find(|a| Some(a.key.as_str()) == asking);
        let mut pending = Pending {
            key: key.into(),
            agent: agent.map(|a| a.key.clone()),
            call: request["tool_use_id"].clone(),
            input: input.clone(),
            question: tool == "AskUserQuestion",
            always: vec![],
        };
        // The allow rule covers this already, except where a mode or a rule of the
        // user asks regardless. Orchestration must not hang on that.
        if self.is_trusted(tool) {
            self.reply(
                &pending,
                json!({"behavior": "allow", "updatedInput": input}),
            );
            return vec![];
        }
        let body = if pending.question {
            let questions = input["questions"].as_array().into_iter().flatten();
            RequestBody::Question {
                questions: questions.map(question).collect(),
            }
        } else {
            let must_ask = request["suppress_always_allow_rule"] == true
                || request["requires_user_interaction"] == true;
            if !must_ask {
                pending.always = always_allow(&request["permission_suggestions"]);
            }
            self.approval(tool, request, covered(&pending.always, input))
        };
        let event = Event::Request {
            key: key.into(),
            agent: pending.agent.clone(),
            call: (!pending.question)
                .then(|| self.open_call(&pending.call))
                .flatten(),
            body,
        };
        self.requests.push(pending);
        vec![event]
    }

    fn approval(&self, tool: &str, request: &Value, always: Option<String>) -> RequestBody {
        let input = &request["input"];
        let (class, title) = tools::describe(tool, input, &self.cwd);
        let why = string(&request["decision_reason"]).map(|why| json!(without_ansi(&why)));
        let whose = match tool {
            "Bash" => "Claude's description",
            _ => "Description",
        };
        let mut notes = vec![
            why.and_then(|why| approval::said("Why Claude Code asks", &why)),
            approval::said(whose, &request["description"]),
        ];
        match (tool, input["command"].as_str(), input["plan"].as_str()) {
            ("Bash", Some(command), _) => {
                notes.push(approval::also(input, &["command", "description"]));
                approval::command(command, &notes, command, always)
            }
            ("ExitPlanMode", _, Some(plan)) => {
                notes.push(approval::also(input, &["plan", "planFilePath"]));
                approval::in_full(&title, &notes, "The plan:", plan, always)
            }
            _ => {
                let edit = class == ToolClass::Edit;
                let diff = edit.then(|| approval::preview(self.read, &self.cwd, input));
                match diff.flatten() {
                    Some(diff) => approval::change(&title, &notes, &diff, always),
                    None => approval::arguments(&title, &notes, input, always),
                }
            }
        }
    }

    fn is_trusted(&self, tool: &str) -> bool {
        let server = tool.strip_prefix("mcp__").and_then(|t| t.split_once("__"));
        let trusted = |name: &str| self.attached.iter().any(|(n, trust)| *trust && n == name);
        server.is_some_and(|(server, _)| trusted(server))
    }

    /// Answer an open request. One that has closed meanwhile is ignored.
    /// The key of the running tool call with this id.
    fn open_call(&self, id: &Value) -> Option<String> {
        let mut open = self.open.iter();
        let call = open.find(|o| *id == o.key.as_str() && matches!(o.body, ItemBody::Tool(_)))?;
        Some(call.key.clone())
    }

    pub fn answer(&mut self, key: &str, answer: Answer) -> Vec<Event> {
        let Some(at) = self.requests.iter().position(|r| r.key == key) else {
            return vec![];
        };
        let request = self.requests.remove(at);
        let deny = |message: &str| json!({"behavior": "deny", "message": message});
        let response = match (answer, request.question) {
            (Answer::Allow { always }, false) => {
                let mut allow = json!({"behavior": "allow", "updatedInput": request.input});
                if always && !request.always.is_empty() {
                    allow["updatedPermissions"] = json!(request.always);
                }
                allow
            }
            (Answer::Answers { answers }, true) => {
                let mut input = request.input.clone();
                let answers = answers.into_iter().map(|(q, a)| (q, json!(a.join(", "))));
                input["answers"] = Value::Object(answers.collect());
                json!({"behavior": "allow", "updatedInput": input})
            }
            (Answer::Deny { reason: Some(r) }, _) if !r.trim().is_empty() => deny(&r),
            (_, true) => deny("The user dismissed the question without answering."),
            (_, false) => deny("The user declined this action."),
        };
        self.reply(&request, response);
        vec![Event::RequestClosed { key: request.key }]
    }

    fn reply(&mut self, request: &Pending, mut response: Value) {
        response["toolUseID"] = request.call.clone();
        self.replies
            .push(json!({"type": "control_response", "response": {
                "subtype": "success",
                "request_id": request.key,
                "response": response,
            }}));
    }
}

impl Message {
    fn add(&mut self, reasoning: bool, index: Option<u64>) -> &mut Block {
        self.blocks.push(Block {
            key: format!("{}/{}", self.id, self.blocks.len()),
            reasoning,
            index,
            complete: false,
        });
        self.blocks.last_mut().expect("just pushed")
    }

    /// The key of the next block of this kind to arrive complete. Such frames carry
    /// no index, but keep the order of the stream.
    fn complete(&mut self, reasoning: bool) -> String {
        let next = |b: &Block| b.reasoning == reasoning && !b.complete;
        let block = match self.blocks.iter().position(next) {
            Some(at) => &mut self.blocks[at],
            None => self.add(reasoning, None),
        };
        block.complete = true;
        block.key.clone()
    }
}

impl Subagent {
    fn event(&self) -> Event {
        Event::Subagent {
            key: self.key.clone(),
            parent: self.parent.clone(),
            name: self.name.clone(),
            task: self.task.clone(),
            model: self.model.clone(),
            status: self.status,
        }
    }
}

fn item(key: String, agent: Option<String>, body: ItemBody, streaming: bool) -> Event {
    Event::Item {
        key,
        agent,
        body,
        streaming,
    }
}

fn prose(reasoning: bool, text: &str) -> ItemBody {
    let text = text.to_string();
    match reasoning {
        true => ItemBody::Reasoning { text },
        false => ItemBody::Text { text },
    }
}

fn notice(source: &Value, agent: Option<String>, level: NoticeLevel, text: String) -> Event {
    let key = frame_key(source, "notice");
    item(key, agent, ItemBody::Notice { level, text }, false)
}

fn frame_key(line: &Value, kind: &str) -> String {
    let unique = line["uuid"].as_str().or(line["name"].as_str());
    format!("{kind}/{}", unique.unwrap_or_default())
}

fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(Into::into)
}

fn failure_text(result: &Value) -> String {
    let errors = result["errors"].as_array().into_iter().flatten();
    let errors: Vec<_> = errors
        .filter_map(Value::as_str)
        .filter(|e| !e.starts_with("[ede_diagnostic]"))
        .collect();
    if !errors.is_empty() {
        return errors.join("\n");
    }
    string(&result["result"]).unwrap_or_else(|| {
        let subtype = result["subtype"].as_str().unwrap_or("error");
        limits::words(subtype)
    })
}

fn question(q: &Value) -> Question {
    let text = q["question"].as_str().unwrap_or_default();
    let options = q["options"].as_array().into_iter().flatten();
    Question {
        // Claude Code looks answers up by the full question.
        key: text.into(),
        header: string(&q["header"]),
        text: text.into(),
        options: options
            .map(|o| Choice {
                label: o["label"].as_str().unwrap_or_default().into(),
                detail: string(&o["description"]),
            })
            .collect(),
        multi: q["multiSelect"] == true,
        free_text: true,
        secret: false,
    }
}

/// The narrowest of the suggested updates, for this session only: the harness would
/// otherwise write rules into the user's repository.
fn always_allow(suggestions: &Value) -> Vec<Value> {
    let suggestions = suggestions.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let kinds = ["addRules", "addDirectories", "setMode"];
    // Rules can also deny or ask.
    let allows = |s: &&Value| s["type"] != "addRules" || s["behavior"] == "allow";
    let of_kind = |kind| {
        let suggestions = suggestions.iter().filter(allows);
        suggestions.filter(move |s| s["type"] == kind)
    };
    let chosen = kinds.iter().find(|kind| of_kind(**kind).next().is_some());
    let for_session = |s: &Value| {
        let mut s = s.clone();
        s["destination"] = "session".into();
        s
    };
    chosen.map_or(vec![], |kind| of_kind(*kind).map(for_session).collect())
}

/// The updates `always_allow` chose, in words.
fn covered(updates: &[Value], input: &Value) -> Option<String> {
    let mut covers = vec![];
    let unknown = |what: &Value| {
        format!(
            "what Claude Code only calls {}",
            approval::code(&what.to_string())
        )
    };
    for update in updates {
        let list = |key: &str| update[key].as_array().filter(|l| !l.is_empty());
        if let Some(rules) = list("rules") {
            let rules = rules
                .iter()
                .map(|r| rule(r, input).unwrap_or_else(|| unknown(r)));
            covers.extend(rules);
        } else if let Some(folders) = list("directories") {
            covers.extend(folders.iter().map(|folder| match folder.as_str() {
                Some(f) => format!("files in {}, as if part of the project", approval::code(f)),
                None => unknown(folder),
            }));
        } else {
            covers.push(match update["mode"].as_str() {
                Some("acceptEdits") => "changes to files in the project, and commands such as \
                                        mkdir, mv and cp there (Claude's mode `acceptEdits`)"
                    .into(),
                Some(mode) => format!("all that Claude's mode {} allows", approval::code(mode)),
                None => unknown(update),
            });
        }
    }
    approval::always(&covers, "in this session")
}

/// <https://code.claude.com/docs/en/permissions>
fn rule(rule: &Value, input: &Value) -> Option<String> {
    let tool = rule["toolName"].as_str()?;
    let Some(content) = rule["ruleContent"].as_str() else {
        let whole = rule["ruleContent"].is_null();
        return whole.then(|| format!("every use of {}", approval::code(tool)));
    };
    // An absolute path has two slashes, a single one starts at the project.
    let path = content
        .strip_prefix('/')
        .filter(|path| path.starts_with('/'));
    let files = approval::like(path.unwrap_or(content));
    let host = content.strip_prefix("domain:");
    // `Edit(*)` is not all files, only those of the project.
    let is_path = matches!(tool, "Read" | "Edit" | "Write") && !content.is_empty();
    if tool != "Bash" && !is_path && approval::is_everything(host.unwrap_or(content)) {
        return Some(format!("every use of {}", approval::code(tool)));
    }
    Some(match (tool, host) {
        ("Bash", _) => {
            // Two ways to write the same.
            let start = content.strip_suffix(":*");
            let pattern = start.map_or(content.into(), |start| format!("{start} *"));
            approval::commands(&pattern, &['*'], input["command"].as_str())
        }
        ("Read", _) => format!("reading files like {files}"),
        ("Edit" | "Write", _) => format!("changes to files like {files}"),
        ("WebFetch", Some(host)) => format!("web pages of {}", approval::like(host)),
        _ => format!("{} for {}", approval::code(tool), approval::like(content)),
    })
}

fn without_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // A colour sequence is `ESC [ ... letter`.
            chars.by_ref().find(char::is_ascii_alphabetic);
        } else {
            out.push(c);
        }
    }
    out
}

/// How a server's name appears inside `mcp__<server>__<tool>`.
pub fn tool_name(server: &str) -> String {
    let keep = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let clean = server.chars().map(|c| if keep(c) { c } else { '_' });
    clean.collect()
}
