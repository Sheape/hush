//! Turns the events of one OpenCode server into hush's.
//!
//! OpenCode calls every conversation a session: ours is the root, and each subagent is
//! a child session whose id is its key here.

use super::tools;
use crate::{Event, TurnOutcome, approval, prompt::one_line};
use hush_core::{
    agent::AgentStatus,
    request::{Answer, Choice, Question, RequestBody},
    transcript::{ItemBody, NoticeLevel, ToolCall, ToolClass, ToolStatus},
    usage::{ContextUse, Cost, CostBasis, Tokens},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

/// Providers that only exist as a subscription.
const PLANS: [&str; 4] = [
    "opencode-go",
    "github-copilot",
    "google-ai-plan",
    "claude-agent",
];

pub struct Decoder {
    pub read: Option<approval::Read>,
    root: String,
    cwd: PathBuf,
    /// Prefixes of MCP tool names.
    mcp: Vec<String>,
    /// Context window by `provider/model`.
    windows: HashMap<String, u64>,
    turn: bool,
    /// An interrupt was sent, so however the turn ends, that is why.
    interrupted: bool,
    /// Subagents stopped along with their parent. OpenCode reports each to the parent,
    /// which starts a run nobody wants.
    stopped: HashSet<String>,
    /// The root is in such a run.
    unwanted: bool,
    /// The turn's prompt, while no run of the root has started on it.
    waiting: Option<String>,
    /// By session. Ordered, so that closing them has a fixed order.
    children: BTreeMap<String, Child>,
    models: HashMap<String, String>,
    /// Items still streaming or running.
    open: BTreeMap<String, (Option<String>, ItemBody)>,
    requests: BTreeMap<String, Pending>,
}

struct Child {
    parent: Option<String>,
    agent: Option<String>,
    task: Option<String>,
    status: AgentStatus,
}

/// An open request and what answering it takes.
#[derive(Debug, Clone)]
pub struct Pending {
    pub session: String,
    pub kind: Asked,
}

#[derive(Debug, Clone)]
pub enum Asked {
    Permission {
        /// The rules that would allow this and everything like it.
        always: Vec<Value>,
    },
    Form {
        fields: Value,
    },
}

/// A provider and a model as one name.
pub fn model_name(model: &Value) -> Option<String> {
    let (provider, id) = (model["providerID"].as_str()?, model["id"].as_str()?);
    Some(format!("{provider}/{id}"))
}

pub fn notice(key: String, agent: Option<String>, level: NoticeLevel, text: String) -> Event {
    Event::Item {
        key,
        agent,
        body: ItemBody::Notice { level, text },
        streaming: false,
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(Into::into)
}

impl Decoder {
    pub fn new(
        root: String,
        cwd: PathBuf,
        mcp: Vec<String>,
        windows: HashMap<String, u64>,
    ) -> Self {
        Self {
            read: None,
            root,
            cwd,
            mcp,
            windows,
            turn: false,
            interrupted: false,
            stopped: HashSet::new(),
            unwanted: false,
            waiting: None,
            children: BTreeMap::new(),
            models: HashMap::new(),
            open: BTreeMap::new(),
            requests: BTreeMap::new(),
        }
    }

    pub fn in_turn(&self) -> bool {
        self.turn
    }

    /// The root started working only to hear that its subagents were stopped.
    pub fn is_unwanted(&self) -> bool {
        self.unwanted && !self.turn
    }

    /// Ours, rather than one a tool started on the side.
    pub fn knows(&self, session: &str) -> bool {
        session == self.root || self.children.contains_key(session)
    }

    pub fn request(&self, key: &str) -> Option<&Pending> {
        self.requests.get(key)
    }

    pub fn request_keys(&self, session: &str) -> Vec<String> {
        let requests = self.requests.iter().filter(|(_, r)| r.session == session);
        requests.map(|(key, _)| key.clone()).collect()
    }

    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// The name of the agent a subagent runs as.
    pub fn agent(&self, child: &str) -> Option<&str> {
        self.children.get(child)?.agent.as_deref()
    }

    /// Sessions that may be working: the root last, because subagents wake it.
    pub fn sessions(&self) -> Vec<String> {
        let children = self.children.iter().filter(|(_, c)| c.status.is_active());
        let mut ids: Vec<String> = children.map(|(id, _)| id.clone()).collect();
        ids.push(self.root.clone());
        ids
    }

    /// A prompt is about to be sent. Counts as the start of the turn, so that a prompt
    /// OpenCode refuses has one too.
    pub fn begin_turn(&mut self) -> Vec<Event> {
        if std::mem::replace(&mut self.turn, true) {
            return vec![];
        }
        vec![Event::TurnStarted]
    }

    /// OpenCode took the turn's prompt and gave it this id.
    pub fn accepted(&mut self, prompt: Option<String>) {
        self.waiting = prompt;
    }

    /// The user stopped everything.
    pub fn interrupt(&mut self) {
        self.interrupted = self.turn;
        let active = self.children.iter().filter(|(_, c)| c.status.is_active());
        self.stopped.extend(active.map(|(id, _)| id.clone()));
    }

    pub fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        if !std::mem::take(&mut self.turn) {
            return vec![];
        }
        self.waiting = None;
        let mut events = self.close_open(None);
        let outcome = match std::mem::take(&mut self.interrupted) {
            true => TurnOutcome::Interrupted,
            false => outcome,
        };
        events.push(Event::TurnEnded(outcome));
        events
    }

    /// The server is gone, and all work with it.
    pub fn finish(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        let status = match outcome {
            TurnOutcome::Failed { .. } if !self.interrupted => AgentStatus::Failed,
            _ => AgentStatus::Stopped,
        };
        let mut events = vec![];
        for session in self.sessions() {
            events.extend(self.end_child(&session, status));
        }
        events.extend(self.end_turn(outcome));
        events
    }

    /// Everything open that belongs to `agent` ends here.
    fn close_open(&mut self, agent: Option<&str>) -> Vec<Event> {
        let mut events = vec![];
        self.open.retain(|key, (owner, body)| {
            if owner.as_deref() != agent {
                return true;
            }
            if let ItemBody::Tool(call) = body {
                call.status = ToolStatus::Cancelled;
            }
            events.push(Event::Item {
                key: key.clone(),
                agent: owner.clone(),
                body: body.clone(),
                streaming: false,
            });
            false
        });
        let session = agent.unwrap_or(&self.root).to_string();
        self.requests.retain(|key, request| {
            let keep = request.session != session;
            if !keep {
                events.push(Event::RequestClosed { key: key.clone() });
            }
            keep
        });
        events
    }

    pub fn close_request(&mut self, key: &str) -> Vec<Event> {
        let closed = self.requests.remove(key).map(|_| key.to_string());
        closed
            .map(|key| Event::RequestClosed { key })
            .into_iter()
            .collect()
    }

    fn subagent(&self, session: &str) -> Vec<Event> {
        let child = self.children.get(session).map(|c| Event::Subagent {
            key: session.into(),
            parent: c.parent.clone(),
            name: c.agent.clone(),
            task: c.task.clone(),
            model: self.models.get(session).cloned(),
            status: c.status,
        });
        child.into_iter().collect()
    }

    fn end_child(&mut self, session: &str, status: AgentStatus) -> Vec<Event> {
        match self.children.get_mut(session) {
            Some(child) if child.status.is_active() => child.status = status,
            _ => return vec![],
        }
        let mut events = self.close_open(Some(session));
        events.extend(self.subagent(session));
        events
    }

    fn announce(&mut self, session: &str, parent: &str, agent: &Value, task: &Value) -> Vec<Event> {
        if self.knows(session) || !self.knows(parent) {
            return vec![];
        }
        let child = Child {
            parent: (parent != self.root).then(|| parent.into()),
            agent: text(agent),
            task: text(task),
            status: AgentStatus::Starting,
        };
        self.children.insert(session.into(), child);
        self.subagent(session)
    }

    pub fn decode(&mut self, event: &Value) -> Vec<Event> {
        let kind = event["type"].as_str().unwrap_or_default();
        let data = &event["data"];
        let session = data["sessionID"].as_str();
        let Some(session) = session.or(data["form"]["sessionID"].as_str()) else {
            return vec![];
        };
        if kind == "session.created" {
            if let Some(model) = model_name(&data["model"]) {
                self.models.insert(session.into(), model);
            }
            let parent = data["parentID"].as_str().unwrap_or_default();
            return self.announce(session, parent, &data["agent"], &data["title"]);
        }
        if !self.knows(session) {
            return vec![];
        }
        let agent = (session != self.root).then(|| session.to_string());
        match kind {
            "session.execution.started" => return self.started(session),
            "session.execution.succeeded" => {
                return self.ended(session, TurnOutcome::Completed);
            }
            "session.execution.interrupted" => {
                return self.ended(session, TurnOutcome::Interrupted);
            }
            "session.execution.failed" => return self.ended(session, failure(&data["error"])),
            "session.inbox.enqueued" => {
                let about = data["item"]["payload"]["metadata"]["childID"].as_str();
                let stopped = about.is_some_and(|child| self.stopped.remove(child));
                let idle = !self.turn || self.waiting.is_some();
                self.unwanted |= stopped && agent.is_none() && idle;
                return vec![];
            }
            "session.inbox.delivered" => {
                self.waiting
                    .take_if(|prompt| data["inboxID"] == prompt.as_str());
                return vec![];
            }
            "session.step.ended" | "session.step.failed" => {
                let message = &data["assistantMessageID"];
                return self.usage(session, agent, message, data);
            }
            // Requests to the model outside a step, such as for a summary.
            "session.usage.recorded" => return self.usage(session, agent, &event["id"], data),
            "session.model.selected" => {
                if let Some(model) = model_name(&data["model"]) {
                    self.models.insert(session.into(), model);
                }
                return vec![];
            }
            "permission.replied" => {
                return self.close_request(data["requestID"].as_str().unwrap_or_default());
            }
            "form.replied" | "form.cancelled" => {
                return self.close_request(data["id"].as_str().unwrap_or_default());
            }
            _ => {}
        }
        // What the root still says between turns is about work that was stopped.
        if agent.is_none() && !self.turn {
            return vec![];
        }
        match kind {
            "session.step.started" => {
                let model = model_name(&data["model"]);
                if model.is_some() && model.as_ref() != self.models.get(session) {
                    self.models.extend(model.map(|m| (session.into(), m)));
                    return self.subagent(session);
                }
                vec![]
            }
            "session.text.started" => self.write(agent, data, "text", None),
            "session.reasoning.started" => self.write(agent, data, "reasoning", None),
            "session.text.delta" => self.append(agent, data, "text"),
            "session.reasoning.delta" => self.append(agent, data, "reasoning"),
            "session.text.ended" => self.write(agent, data, "text", data["text"].as_str()),
            "session.reasoning.ended" => {
                self.write(agent, data, "reasoning", data["text"].as_str())
            }
            "session.tool.input.started" => self.tool(agent, data, |call| {
                call.name = data["name"].as_str().unwrap_or("tool").into();
            }),
            "session.tool.called" => {
                self.tool(agent, data, |call| call.input = data["input"].clone())
            }
            "session.tool.progress" => self.spawned(session, data),
            "session.tool.success" | "session.tool.failed" => {
                let mut events = self.spawned(session, data);
                events.extend(self.tool(agent, data, |call| tools::settle(call, data)));
                events
            }
            "session.retry.scheduled" => {
                let message = data["assistantMessageID"].as_str().unwrap_or_default();
                let why = one_line(data["error"]["message"].as_str().unwrap_or("error"), 300);
                let text = format!("Trying again after a failed request: {why}");
                let key = format!("{message}/retry");
                vec![notice(key, agent, NoticeLevel::Warning, text)]
            }
            "session.compaction.ended" | "session.compaction.failed" => {
                let key = event["id"].as_str().unwrap_or(kind).to_string();
                let (level, text) = match data["error"]["message"].as_str() {
                    None => (
                        NoticeLevel::Info,
                        "Summarised the conversation to free up context.".into(),
                    ),
                    Some(why) => (
                        NoticeLevel::Warning,
                        format!(
                            "Could not summarise the conversation: {}",
                            one_line(why, 300)
                        ),
                    ),
                };
                vec![notice(key, agent, level, text)]
            }
            "permission.asked" => self.asked(session, agent, data),
            "form.created" => self.form(session, agent, &data["form"]),
            _ => {
                tracing::debug!(kind, "skipped an OpenCode event");
                vec![]
            }
        }
    }

    fn started(&mut self, session: &str) -> Vec<Event> {
        if session != self.root {
            if let Some(child) = self.children.get_mut(session) {
                child.status = AgentStatus::Working;
            }
            return self.subagent(session);
        }
        match self.unwanted {
            true => vec![],
            false => self.begin_turn(),
        }
    }

    pub fn ended(&mut self, session: &str, outcome: TurnOutcome) -> Vec<Event> {
        if session == self.root {
            let unwanted = std::mem::take(&mut self.unwanted);
            // The prompt came in meanwhile and did not join, so its own run follows. A run
            // that failed before it read anything can be the prompt's own, and so can one
            // that hush stopped.
            let failed = !matches!(outcome, TurnOutcome::Completed | TurnOutcome::Interrupted);
            if self.waiting.is_some() && (unwanted || !failed && !self.interrupted) {
                return vec![];
            }
            return self.end_turn(outcome);
        }
        let status = match outcome {
            TurnOutcome::Completed => AgentStatus::Done,
            TurnOutcome::Interrupted => AgentStatus::Stopped,
            TurnOutcome::LimitReached { .. } | TurnOutcome::Failed { .. } => AgentStatus::Failed,
        };
        self.end_child(session, status)
    }

    /// Start a text or, with `whole`, end it: the full text replaces the pieces.
    fn write(
        &mut self,
        agent: Option<String>,
        data: &Value,
        kind: &str,
        whole: Option<&str>,
    ) -> Vec<Event> {
        let text = whole.unwrap_or_default().to_string();
        let body = match kind {
            "text" => ItemBody::Text { text },
            _ => ItemBody::Reasoning { text },
        };
        self.item(part_key(data, kind), agent, body, whole.is_none())
    }

    fn append(&mut self, agent: Option<String>, data: &Value, kind: &str) -> Vec<Event> {
        let key = part_key(data, kind);
        let mut events = vec![];
        if !self.open.contains_key(&key) {
            events = self.write(agent, data, kind, None);
        }
        let open = self.open.get_mut(&key);
        let text = data["delta"].as_str().unwrap_or_default().to_string();
        if let Some(whole) = open.and_then(|(_, body)| body.stream_text_mut()) {
            whole.push_str(&text);
            events.push(Event::Delta { key, text });
        }
        events
    }

    /// Report an item, and remember it for as long as it is open.
    fn item(
        &mut self,
        key: String,
        agent: Option<String>,
        body: ItemBody,
        open: bool,
    ) -> Vec<Event> {
        let running = matches!(&body, ItemBody::Tool(_));
        match open {
            true => {
                let entry = (agent.clone(), body.clone());
                self.open.insert(key.clone(), entry);
            }
            false => {
                self.open.remove(&key);
            }
        }
        vec![Event::Item {
            key,
            agent,
            body,
            streaming: open && !running,
        }]
    }

    fn tool(
        &mut self,
        agent: Option<String>,
        data: &Value,
        change: impl FnOnce(&mut ToolCall),
    ) -> Vec<Event> {
        let id = data["id"].as_str().unwrap_or_default();
        // Some models number their calls anew in every message.
        let key = tool_key(&data["assistantMessageID"], id);
        let mut call = match self.open.get(&key) {
            Some((_, ItemBody::Tool(call))) => call.clone(),
            _ => ToolCall {
                call_id: id.into(),
                name: "tool".into(),
                class: ToolClass::Other,
                title: String::new(),
                input: Value::Null,
                output: String::new(),
                diff: None,
                status: ToolStatus::Running,
                exit_code: None,
            },
        };
        change(&mut call);
        call.class = tools::class(&call.name, &self.mcp);
        call.title = tools::title(&call.name, &call.input, &self.cwd, &self.mcp);
        let open = call.status == ToolStatus::Running;
        let mut events = vec![];
        if call.name == "todowrite"
            && call.status == ToolStatus::Ok
            && let Some(steps) = tools::plan(&call.input)
        {
            let owner = agent.as_deref().unwrap_or(&self.root);
            events.push(Event::Item {
                key: format!("{owner}/plan"),
                agent: agent.clone(),
                body: ItemBody::Plan { steps },
                streaming: false,
            });
        }
        events.extend(self.item(key, agent, ItemBody::Tool(call), open));
        events
    }

    /// A subagent continued from an earlier hush session has no `session.created`.
    fn spawned(&mut self, parent: &str, data: &Value) -> Vec<Event> {
        let Some(child) = data["metadata"]["sessionID"].as_str() else {
            return vec![];
        };
        let key = tool_key(
            &data["assistantMessageID"],
            data["id"].as_str().unwrap_or_default(),
        );
        let input = match self.open.get(&key) {
            Some((_, ItemBody::Tool(call))) if call.class == ToolClass::Agent => call.input.clone(),
            _ => return vec![],
        };
        self.announce(child, parent, &input["agent"], &input["description"])
    }

    fn usage(
        &mut self,
        session: &str,
        agent: Option<String>,
        key: &Value,
        data: &Value,
    ) -> Vec<Event> {
        let counts = &data["tokens"];
        if !counts.is_object() {
            return vec![];
        }
        let count = |value: &Value| value.as_u64().unwrap_or(0);
        let reasoning = count(&counts["reasoning"]);
        let tokens = Tokens {
            input: count(&counts["input"]),
            cache_read: count(&counts["cache"]["read"]),
            cache_write: count(&counts["cache"]["write"]),
            // OpenCode counts reasoning beside the output, hush inside it.
            output: count(&counts["output"]) + reasoning,
            reasoning,
        };
        let model = self.models.get(session).cloned().unwrap_or_default();
        let provider = model.split('/').next().unwrap_or_default();
        let mut events = vec![Event::Usage {
            key: key.as_str().unwrap_or_default().into(),
            agent: agent.clone(),
            tokens,
            // Zero means free, on a plan or unknown, and OpenCode does not say which.
            cost: data["cost"]
                .as_f64()
                .filter(|usd| *usd > 0.0)
                .map(|usd| Cost::from_usd(usd, CostBasis::Reported)),
            on_plan: PLANS.contains(&provider).then_some(true),
            model: model.clone(),
        }];
        if data["assistantMessageID"].is_string() {
            events.push(Event::Context {
                agent,
                context: ContextUse {
                    used: tokens.total(),
                    window: self.windows.get(&model).copied(),
                },
            });
        }
        events
    }

    fn asked(&mut self, session: &str, agent: Option<String>, data: &Value) -> Vec<Event> {
        let Some(key) = text(&data["id"]).filter(|k| !self.requests.contains_key(k)) else {
            return vec![];
        };
        let action = data["action"].as_str().unwrap_or_default();
        let list = |value: &Value| -> Vec<String> {
            let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
            items.iter().filter_map(text).collect()
        };
        let source = &data["source"];
        let call_key = tool_key(&source["messageID"], source["id"].as_str().unwrap_or(""));
        let call = match self.open.get(&call_key) {
            Some((_, ItemBody::Tool(call))) => Some(call),
            _ => None,
        };
        let resources = list(&data["resources"]).join(", ");
        let anything = resources.is_empty() || resources == "*";
        let title = match (action, call) {
            ("external_directory", _) => format!("Outside the project: {resources}"),
            // A command is asked about in parts; show it as it will run.
            ("shell", Some(call)) => call.title.clone(),
            _ if anything => action.to_string(),
            _ => format!("{action} {resources}"),
        };
        // Managed settings can demand to be asked every time.
        let required = data["metadata"]["required"] == true;
        let save = if required {
            vec![]
        } else {
            list(&data["save"])
        };
        let always: Vec<Value> = save
            .iter()
            .map(|pattern| json!({"action": action, "resource": pattern, "effect": "allow"}))
            .collect();
        let body = self.approval(&title, call, data, tools::covered(&always, call));
        let kind = Asked::Permission { always };
        let call = call.map(|_| call_key);
        self.requests.insert(
            key.clone(),
            Pending {
                session: session.into(),
                kind,
            },
        );
        vec![Event::Request {
            key,
            agent,
            call,
            body,
        }]
    }

    fn approval(
        &self,
        title: &str,
        call: Option<&ToolCall>,
        data: &Value,
        always: Option<String>,
    ) -> RequestBody {
        let mut notes = vec![approval::said("OpenCode says", &data["message"])];
        let Some(ToolCall { name, input, .. }) = call else {
            let known = json!({"action": data["action"], "resources": data["resources"],
                               "metadata": data["metadata"]});
            return approval::arguments(title, &notes, &known, always);
        };
        if let ("shell", Some(command)) = (name.as_str(), input["command"].as_str()) {
            let shown = ["command", "description", "workdir"];
            notes.push(approval::said(
                "The agent's description",
                &input["description"],
            ));
            notes.push(approval::folder(&self.cwd, &input["workdir"]));
            notes.push(approval::also(input, &shown));
            return approval::command(title, &notes, command, always);
        }
        if data["action"] != name.as_str() {
            notes.push(Some(format!("Asked by the tool {name}")));
        }
        let edit = tools::class(name, &self.mcp) == ToolClass::Edit;
        let preview = || approval::preview(self.read, &self.cwd, input);
        let diff = tools::diff(&data["metadata"]).or_else(|| edit.then(preview).flatten());
        match (diff, input["patchText"].as_str()) {
            (Some(diff), _) => approval::change(title, &notes, &diff, always),
            (None, Some(patch)) if edit => {
                notes.push(approval::also(input, &["patchText"]));
                approval::in_full(title, &notes, "The whole patch:", patch, always)
            }
            _ => approval::arguments(title, &notes, input, always),
        }
    }

    fn form(&mut self, session: &str, agent: Option<String>, form: &Value) -> Vec<Event> {
        let Some(key) = text(&form["id"]).filter(|k| !self.requests.contains_key(k)) else {
            return vec![];
        };
        let fields = form["fields"].as_array().cloned().unwrap_or_default();
        let fields = fields.iter().filter(|f| f["hidden"] != true);
        let body = RequestBody::Question {
            questions: fields.map(question).collect(),
        };
        let fields = form["fields"].clone();
        let kind = Asked::Form { fields };
        self.requests.insert(
            key.clone(),
            Pending {
                session: session.into(),
                kind,
            },
        );
        vec![Event::Request {
            key,
            agent,
            call: None,
            body,
        }]
    }

    /// Bring a session up to date from its stored messages after events were missed.
    /// Items keep their keys, so what was already reported is only replaced.
    pub fn replay(&mut self, session: &str, messages: &[Value]) -> Vec<Event> {
        let agent = (session != self.root).then(|| session.to_string());
        let mut events = vec![];
        for message in messages.iter().filter(|m| m["type"] == "assistant") {
            let id = &message["id"];
            let done = message["time"]["completed"].is_number();
            let (mut texts, mut thoughts) = (0, 0);
            for part in message["content"].as_array().into_iter().flatten() {
                let kind = part["type"].as_str().unwrap_or_default();
                let ordinal = match kind {
                    "text" => &mut texts,
                    "reasoning" => &mut thoughts,
                    "tool" => {
                        events.extend(self.replay_tool(session, agent.clone(), id, part));
                        continue;
                    }
                    _ => continue,
                };
                let at = json!({"assistantMessageID": id, "ordinal": ordinal});
                *ordinal += 1;
                let whole = part["text"].as_str().unwrap_or_default();
                events.extend(match done {
                    true => self.write(agent.clone(), &at, kind, Some(whole)),
                    false => {
                        let text = whole.to_string();
                        let body = match kind {
                            "text" => ItemBody::Text { text },
                            _ => ItemBody::Reasoning { text },
                        };
                        self.item(part_key(&at, kind), agent.clone(), body, true)
                    }
                });
            }
            if done {
                self.models
                    .extend(model_name(&message["model"]).map(|m| (session.into(), m)));
                let step = json!({
                    "assistantMessageID": id,
                    "tokens": message["tokens"],
                    "cost": message["cost"],
                });
                events.extend(self.usage(session, agent.clone(), id, &step));
            }
        }
        events
    }

    fn replay_tool(
        &mut self,
        session: &str,
        agent: Option<String>,
        message: &Value,
        part: &Value,
    ) -> Vec<Event> {
        let state = &part["state"];
        let at = json!({
            "assistantMessageID": message,
            "id": part["id"],
            "metadata": state["metadata"],
        });
        let name = part["name"].as_str().unwrap_or("tool");
        let mut events = self.tool(agent.clone(), &at, |call| {
            call.name = name.into();
            if state["input"].is_object() {
                call.input = state["input"].clone();
            }
        });
        events.extend(self.spawned(session, &at));
        if let Some("completed" | "error") = state["status"].as_str() {
            events.extend(self.tool(agent, &at, |call| tools::settle(call, state)));
        }
        events
    }
}

fn part_key(data: &Value, kind: &str) -> String {
    let message = data["assistantMessageID"].as_str().unwrap_or_default();
    format!("{message}/{kind}/{}", data["ordinal"].as_u64().unwrap_or(0))
}

fn tool_key(message: &Value, id: &str) -> String {
    format!("{}/{id}", message.as_str().unwrap_or_default())
}

fn question(field: &Value) -> Question {
    let choice = |label: &str| Choice {
        label: label.into(),
        detail: None,
    };
    let kind = field["type"].as_str().unwrap_or_default();
    let mut options: Vec<Choice> = field["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            Some(Choice {
                label: text(&o["label"]).or(text(&o["value"]))?,
                detail: text(&o["description"]),
            })
        })
        .collect();
    match kind {
        "boolean" => options = vec![choice("Yes"), choice("No")],
        "external" => options = vec![choice("Done")],
        _ => {}
    }
    let title = text(&field["title"]);
    let description = text(&field["description"]);
    let mut words = description
        .clone()
        .or(title.clone())
        .or(text(&field["key"]))
        .unwrap_or_default();
    if let Some(url) = field["url"].as_str() {
        words = format!("{words}\n{url}");
    }
    Question {
        key: field["key"].as_str().unwrap_or_default().into(),
        header: title.filter(|_| description.is_some()),
        text: words,
        free_text: field["custom"] == true || options.is_empty(),
        multi: kind == "multiselect",
        options,
        secret: false,
    }
}

/// The answers in the types the form's fields want. Unanswered fields are left out.
pub fn form_answer(fields: &Value, answers: &[(String, Vec<String>)]) -> Value {
    let mut filled = Map::new();
    for field in fields.as_array().into_iter().flatten() {
        let key = field["key"].as_str().unwrap_or_default();
        let Some((_, chosen)) = answers.iter().find(|(k, c)| k == key && !c.is_empty()) else {
            continue;
        };
        // The user saw labels; OpenCode wants the values behind them.
        let value = |label: &String| {
            let mut options = field["options"].as_array().into_iter().flatten();
            let option = options.find(|o| o["label"] == label.as_str());
            option.map_or_else(|| json!(label), |o| o["value"].clone())
        };
        let answer = match field["type"].as_str() {
            Some("multiselect") => chosen.iter().map(value).collect(),
            Some("boolean") => json!(chosen[0] == "Yes"),
            Some("number" | "integer") => {
                let number = chosen[0].trim();
                let whole = number.parse::<i64>().map(Value::from);
                whole.unwrap_or_else(|_| number.parse::<f64>().map_or(json!(number), Value::from))
            }
            Some("external") => continue,
            _ => value(&chosen[0]),
        };
        filled.insert(key.into(), answer);
    }
    Value::Object(filled)
}

/// What to tell the model about a "no". Without a message OpenCode ends the turn.
pub fn refusal(answer: &Answer) -> String {
    let reason = match answer {
        Answer::Deny { reason } => reason.as_deref().map(str::trim),
        _ => None,
    };
    match reason.filter(|r| !r.is_empty()) {
        Some(reason) => format!("The user declined this: {reason}"),
        None => "The user declined this. Do not try it again; continue without it or ask what to \
                 do instead."
            .into(),
    }
}

fn failure(error: &Value) -> TurnOutcome {
    let kind = error["type"].as_str().unwrap_or_default();
    let mut message = one_line(
        error["message"]
            .as_str()
            .unwrap_or("OpenCode gave no reason"),
        500,
    );
    let limited = match kind {
        // 402 is an empty prepaid balance, which no reset refills.
        "provider.quota" => error["status"] != 402,
        "provider.rate-limit" => !is_outage(&error["response"]["body"]),
        _ => false,
    };
    if limited {
        return TurnOutcome::LimitReached { message };
    }
    if kind == "provider.auth" {
        message.push_str(" Run `opencode auth login` in a terminal to sign in again.");
    }
    TurnOutcome::Failed { message }
}

/// An overloaded provider also answers 429.
fn is_outage(body: &Value) -> bool {
    let body: Value = serde_json::from_str(body.as_str().unwrap_or_default()).unwrap_or_default();
    let error = &body["error"];
    [&error["type"], &error["code"]].into_iter().any(|v| {
        matches!(
            v.as_str(),
            Some("server_error" | "overloaded_error" | "server_is_overloaded")
        )
    })
}

/// What OpenCode stores about how a session's last run ended.
pub fn stored_outcome(session: &Value) -> TurnOutcome {
    match session["outcome"].as_str() {
        Some("succeeded") => TurnOutcome::Completed,
        Some("interrupted") => TurnOutcome::Interrupted,
        _ => TurnOutcome::Failed {
            message: "OpenCode stopped working on this without saying why.".into(),
        },
    }
}
