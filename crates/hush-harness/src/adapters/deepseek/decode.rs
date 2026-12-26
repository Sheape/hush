//! Turns `dsh --profile sdk` frames into events.
//!
//! dsh reports finished facts only: a message arrives whole when the model step
//! ends, so no item here ever streams.

use crate::{Event, TurnOutcome, approval, prompt::one_line};
use hush_core::{
    agent::AgentStatus,
    request::{Answer, Choice, Question, RequestBody},
    transcript::{ItemBody, NoticeLevel, PlanStep, StepState, ToolCall, ToolClass, ToolStatus},
    usage::{ContextUse, Tokens},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

const TITLE: usize = 200;

/// State for one hush session. It outlives the dsh process, which is replaced after
/// an interrupt.
pub struct Decoder {
    pub read: Option<approval::Read>,
    /// The session's own id. Every other id on the wire is a subagent's.
    root: String,
    cwd: PathBuf,
    in_turn: bool,
    /// No turn of dsh's has taken up hush's prompt yet.
    prompt_waits: bool,
    /// dsh started its turn to hear of a finished subagent.
    about_subagent: bool,
    plan_mode: Option<bool>,
    tools: Vec<OpenTool>,
    requests: Vec<OpenRequest>,
    children: BTreeMap<String, Child>,
    windows: HashMap<String, u64>,
}

struct OpenTool {
    session: String,
    key: String,
    call: ToolCall,
}

struct OpenRequest {
    key: String,
    session: String,
    /// JSON-RPC id the reply goes to.
    id: Value,
    ask: Ask,
}

enum Ask {
    Approval {
        call: Option<String>,
    },
    Questions {
        request: String,
        /// Question id and its option labels.
        questions: Vec<(String, Vec<String>)>,
    },
}

#[derive(Clone)]
struct Child {
    parent: Option<String>,
    name: Option<String>,
    task: Option<String>,
    model: Option<String>,
    status: AgentStatus,
}

impl Decoder {
    pub fn new(root: String, cwd: PathBuf) -> Self {
        Self {
            read: None,
            root,
            cwd,
            in_turn: false,
            prompt_waits: false,
            about_subagent: false,
            plan_mode: None,
            tools: vec![],
            requests: vec![],
            children: BTreeMap::new(),
            windows: HashMap::new(),
        }
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// Whether plan mode is on, once dsh has said so.
    pub fn plan_mode(&self) -> Option<bool> {
        self.plan_mode
    }

    pub fn set_plan_mode(&mut self, on: bool) {
        self.plan_mode = Some(on);
    }

    pub fn subagents_active(&self) -> bool {
        self.children.values().any(|c| c.status.is_active())
    }

    pub fn is_open(&self, id: &Value) -> bool {
        self.requests.iter().any(|r| r.id == *id)
    }

    /// hush is about to send a prompt.
    pub fn prompted(&mut self) -> Vec<Event> {
        self.prompt_waits = true;
        self.begin_turn()
    }

    /// Open a turn before dsh confirms it. Its own `turn/start` is then absorbed.
    fn begin_turn(&mut self) -> Vec<Event> {
        if std::mem::replace(&mut self.in_turn, true) {
            return vec![];
        }
        vec![Event::TurnStarted]
    }

    /// The one place a turn ends, so that nothing of it stays open.
    pub fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        if !std::mem::replace(&mut self.in_turn, false) {
            return vec![];
        }
        self.prompt_waits = false;
        let mut out = self.close_items(&self.root.clone());
        out.push(Event::TurnEnded(outcome));
        out
    }

    /// The process is gone and took its subagents along.
    pub fn stop_subagents(&mut self, status: AgentStatus) -> Vec<Event> {
        let active: Vec<String> = self
            .children
            .iter()
            .filter(|(_, c)| c.status.is_active())
            .map(|(id, _)| id.clone())
            .collect();
        active
            .iter()
            .flat_map(|id| self.set_status(id, status))
            .collect()
    }

    /// The JSON-RPC id and result answering request `key`.
    pub fn answer(&mut self, key: &str, answer: &Answer) -> Option<(Value, Value, Event)> {
        let at = self.requests.iter().position(|r| r.key == key)?;
        let request = self.requests.remove(at);
        let result = match (&request.ask, answer) {
            // dsh has neither "always" nor a place for the reason.
            (Ask::Approval { .. }, Answer::Allow { .. }) => json!({"outcome": "allowed-once"}),
            (Ask::Approval { .. }, Answer::Deny { .. }) => json!({"outcome": "rejected"}),
            (Ask::Approval { .. }, _) => json!({"outcome": "cancelled"}),
            (Ask::Questions { questions, .. }, Answer::Answers { answers }) => {
                json!({"answers": questions.iter().map(|q| reply_to(q, answers)).collect::<Vec<_>>()})
            }
            (Ask::Questions { .. }, _) => json!({"cancelled": true}),
        };
        let closed = Event::RequestClosed { key: request.key };
        Some((request.id, result, closed))
    }

    pub fn decode(&mut self, message: &Value) -> Vec<Event> {
        let Some(method) = message["method"].as_str() else {
            return vec![];
        };
        let params = &message["params"];
        let session = params["sessionId"]
            .as_str()
            .unwrap_or(&self.root)
            .to_string();
        match method {
            "session.event" => self.session_event(&session, &params["event"]),
            "approval/request" => self.approval(&session, &message["id"], params),
            "user-question/ask" => self.questions(&session, &message["id"], params),
            "user-question.cancelled" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                self.close_requests(
                    |r| matches!(&r.ask, Ask::Questions { request, .. } if request == id),
                )
            }
            "subagent.started" => {
                let child = text(&params["childSessionId"]);
                let parent = text(&params["parentSessionId"]);
                child.map_or(vec![], |c| self.announce(&c, parent.as_deref()))
            }
            "subagent.finished" => {
                let status = match (params["status"].as_str(), params["stopReason"].as_str()) {
                    (_, Some("aborted")) => AgentStatus::Stopped,
                    (Some("ok"), _) => AgentStatus::Done,
                    _ => AgentStatus::Failed,
                };
                // Normally the child's own `turn/end` came first and said the same.
                match text(&params["childSessionId"]) {
                    Some(c) if self.is_active(&c) => self.set_status(&c, status),
                    _ => vec![],
                }
            }
            "session.status" | "session.query.completed" => vec![],
            other => {
                tracing::debug!(method = other, "skipped a dsh message");
                vec![]
            }
        }
    }

    fn session_event(&mut self, session: &str, event: &Value) -> Vec<Event> {
        let data = &event["data"];
        let mut out = self.announce(session, None);
        let root = session == self.root;
        let agent = self.agent(session);
        match event["type"].as_str().unwrap_or_default() {
            "turn/start" if root => {
                self.about_subagent = false;
                out.extend(self.begin_turn());
            }
            "turn/start" => out.extend(self.set_status(session, AgentStatus::Working)),
            "user/message" if root => match data["source"]["kind"].as_str() {
                Some("user") => self.prompt_waits = false,
                Some("subagent-settled") => self.about_subagent = true,
                _ => {}
            },
            // dsh keeps the prompt for its next turn, which is the one to report.
            "turn/end" if root && self.about_subagent && self.prompt_waits => {
                out.extend(self.close_items(session));
            }
            "turn/end" => {
                let reason = &data["reason"];
                if reason["kind"] == "max-tokens" {
                    let text = "The model stopped at its output token limit.".to_string();
                    let key = format!("{session}:{}:max-tokens", data["turn"]);
                    out.push(notice(key, agent, NoticeLevel::Warning, text));
                }
                let outcome = outcome(reason);
                out.extend(if root {
                    self.end_turn(outcome)
                } else {
                    self.set_status(session, status_of(&outcome))
                });
            }
            "assistant/message" => out.extend(self.assistant(session, agent, event)),
            "tool/call" => out.extend(self.tool_call(session, agent, data)),
            "tool/result" => out.extend(self.tool_result(session, agent, data)),
            "todo/write" => {
                let steps = list(&data["todos"]).iter().map(plan_step).collect();
                out.push(item(
                    format!("{session}:todos"),
                    agent,
                    ItemBody::Plan { steps },
                ));
            }
            "request/context" => {
                if let Some(window) = data["contextWindow"].as_u64() {
                    self.windows.insert(session.to_string(), window);
                }
                out.extend(self.describe(session, |c| set(&mut c.model, &data["model"])));
            }
            "model/selection" => {
                out.extend(self.describe(session, |c| set(&mut c.model, &data["model"])));
            }
            "subagent/descriptor" => {
                out.extend(self.describe(session, |c| set(&mut c.task, &data["label"])));
            }
            "subagent/catalog" => {
                if let Some(child) = text(&data["childId"]) {
                    out.extend(self.announce(&child, Some(session)));
                    out.extend(self.describe(&child, |c| {
                        set(&mut c.name, &data["name"]);
                        set(&mut c.task, &data["label"]);
                    }));
                }
            }
            "plan/mode" if root => self.plan_mode = data["active"].as_bool(),
            "llm/retry" => {
                let why = data["failure"]["message"]
                    .as_str()
                    .unwrap_or("no reason given");
                let limit = data["maxRetries"].as_u64();
                let limit = limit.map_or(String::new(), |n| format!(" of {n}"));
                let text = format!(
                    "Model request failed, retry {}{limit}: {why}",
                    data["retry"]
                );
                let key = format!("{session}:{}.{}:retry", data["turn"], data["step"]);
                out.push(notice(key, agent, NoticeLevel::Warning, text));
            }
            "compaction/summary" => {
                let key =
                    text(&data["compactionId"]).unwrap_or_else(|| fallback_key(session, event));
                out.extend(usage(
                    key,
                    agent,
                    &data["provider"],
                    &data["model"],
                    &data["usage"],
                ));
            }
            "compaction/end" => {
                let key = format!(
                    "{session}:{}",
                    data["compactionId"].as_str().unwrap_or("compaction")
                );
                let (level, text) = match data["error"].as_str() {
                    None => (NoticeLevel::Info, "Context compacted.".to_string()),
                    Some(why) => (NoticeLevel::Warning, format!("Compaction failed: {why}")),
                };
                out.push(notice(key, agent, level, text));
            }
            other => tracing::debug!(kind = other, "skipped a dsh event"),
        }
        out
    }

    fn assistant(&mut self, session: &str, agent: Option<String>, event: &Value) -> Vec<Event> {
        let data = &event["data"];
        let message = &data["message"];
        let id = text(&message["id"]).unwrap_or_else(|| fallback_key(session, event));
        let mut out = vec![];
        for (index, block) in list(&message["content"]).iter().enumerate() {
            let Some(text) = text(&block["text"]).filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            let body = match block["type"].as_str() {
                Some("text") => ItemBody::Text { text },
                Some("reasoning") => ItemBody::Reasoning { text },
                // Tool calls follow as `tool/call`.
                _ => continue,
            };
            out.push(item(format!("{id}/{index}"), agent.clone(), body));
        }
        let source = &message["source"];
        let used = usage(
            id,
            agent.clone(),
            &source["provider"],
            &source["model"],
            &data["usage"],
        );
        if let Some(Event::Usage { tokens, .. }) = &used {
            let context = ContextUse {
                used: tokens.total(),
                window: self.windows.get(session).copied(),
            };
            out.extend(used);
            out.push(Event::Context { agent, context });
        }
        out
    }

    fn tool_call(&mut self, session: &str, agent: Option<String>, data: &Value) -> Vec<Event> {
        let name = text(&data["name"]).unwrap_or_default();
        // `todo/write` carries the same list, already checked.
        if name == "todo_write" {
            return vec![];
        }
        let call_id = text(&data["callId"]).unwrap_or_default();
        // The model wrote the arguments, so they may be broken JSON.
        let raw = data["arguments"].as_str().unwrap_or_default();
        let input = serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
        let call = ToolCall {
            class: class(&name),
            title: title(&name, &input, &self.cwd),
            call_id: call_id.clone(),
            name,
            input,
            output: String::new(),
            diff: None,
            status: ToolStatus::Running,
            exit_code: None,
        };
        // Providers do not promise call ids unique beyond a turn.
        let key = format!("{session}:{}:{call_id}", data["turn"]);
        self.tools.push(OpenTool {
            session: session.to_string(),
            key: key.clone(),
            call: call.clone(),
        });
        vec![item(key, agent, ItemBody::Tool(call))]
    }

    fn tool_result(&mut self, session: &str, agent: Option<String>, data: &Value) -> Vec<Event> {
        let message = &data["message"];
        let id = message["toolCallId"].as_str().unwrap_or_default();
        let mut out = self.close_requests(|r| {
            r.session == session
                && matches!(&r.ask, Ask::Approval { call: Some(call) } if call == id)
        });
        let open = |t: &OpenTool| t.session == session && t.call.call_id == id;
        let Some(at) = self.tools.iter().position(open) else {
            return out;
        };
        let OpenTool { key, mut call, .. } = self.tools.remove(at);
        call.output = output(&message["content"]);
        call.diff = unified_diff(&data["meta"]["diffs"]);
        call.status = match data["error"]["code"].as_str() {
            Some(
                "SANDBOX_ESCALATION_REJECTED" | "SANDBOX_ESCALATION_CANCELLED" | "ASK_CANCELLED",
            ) => ToolStatus::Declined,
            Some("ABORTED" | "ASK_ABORTED") => ToolStatus::Cancelled,
            _ if message["isError"] == true => ToolStatus::Failed,
            _ => ToolStatus::Ok,
        };
        if call.class == ToolClass::Command && call.status == ToolStatus::Ok {
            read_exit_code(&mut call);
        }
        out.push(item(key, agent, ItemBody::Tool(call)));
        out
    }

    fn approval(&mut self, session: &str, id: &Value, params: &Value) -> Vec<Event> {
        let call = text(&params["callId"]);
        // The request names only the tool. What it wants to do is in the earlier call.
        let known = call.as_ref().and_then(|id| self.open_tool(session, id));
        let body = match known {
            Some(tool) => self.approve_call(&tool.call, &params["reason"]),
            None => {
                let tool = params["toolName"].as_str().unwrap_or("a tool");
                let unknown = "DeepSeek did not say what exactly it wants to do.".into();
                let reason = approval::said("Reason given", &params["reason"]);
                approval::arguments(tool, &[Some(unknown), reason], &Value::Null, None)
            }
        };
        self.request(session, id, Ask::Approval { call }, body)
    }

    fn open_tool(&self, session: &str, id: &str) -> Option<&OpenTool> {
        let mut tools = self.tools.iter();
        tools.find(|t| t.session == session && t.call.call_id == id)
    }

    fn approve_call(&self, call: &ToolCall, reason: &Value) -> RequestBody {
        let (title, input) = (&call.title, &call.input);
        let mut notes = vec![approval::said("Reason given", reason)];
        let command = input["command"].as_str();
        if let (ToolClass::Command, Some(command)) = (call.class, command) {
            let shown = ["command", "description", "justification", "workdir"];
            notes.push(approval::folder(&self.cwd, &input["workdir"]));
            notes.push(approval::also(input, &shown));
            return approval::command(command, &notes, command, None);
        }
        if call.class == ToolClass::Edit {
            // These say how it may write, not what.
            let mut edit = input.clone();
            let mut sandbox = Map::new();
            for key in ["sandbox_permissions", "justification"] {
                let value = edit.as_object_mut().and_then(|e| e.remove(key));
                sandbox.extend(value.map(|value| (key.to_string(), value)));
            }
            notes.push(approval::also(&sandbox.into(), &["justification"]));
            if let Some(patch) = edit["input"].as_str() {
                notes.push(approval::also(&edit, &["input"]));
                return approval::in_full(title, &notes, "The whole patch:", patch, None);
            }
            if let Some(diff) = approval::preview(self.read, &self.cwd, &edit) {
                return approval::change(title, &notes, &diff, None);
            }
        }
        approval::arguments(title, &notes[..1], input, None)
    }

    fn questions(&mut self, session: &str, id: &Value, params: &Value) -> Vec<Event> {
        let questions: Vec<Question> = list(&params["questions"]).iter().map(question).collect();
        let ask = Ask::Questions {
            request: text(&params["requestId"]).unwrap_or_default(),
            questions: questions
                .iter()
                .map(|q| {
                    let labels = q.options.iter().map(|o| o.label.clone()).collect();
                    (q.key.clone(), labels)
                })
                .collect(),
        };
        self.request(session, id, ask, RequestBody::Question { questions })
    }

    fn request(&mut self, session: &str, id: &Value, ask: Ask, body: RequestBody) -> Vec<Event> {
        let call = match &ask {
            Ask::Approval { call: Some(id) } => self.open_tool(session, id).map(|t| t.key.clone()),
            _ => None,
        };
        let mut out = self.announce(session, None);
        let key = id.as_str().map_or(id.to_string(), str::to_string);
        self.requests.push(OpenRequest {
            key: key.clone(),
            session: session.to_string(),
            id: id.clone(),
            ask,
        });
        let agent = self.agent(session);
        out.push(Event::Request {
            key,
            agent,
            call,
            body,
        });
        out
    }

    fn close_requests(&mut self, which: impl Fn(&OpenRequest) -> bool) -> Vec<Event> {
        self.requests
            .extract_if(.., |r| which(r))
            .map(|r| Event::RequestClosed { key: r.key })
            .collect()
    }

    fn close_items(&mut self, session: &str) -> Vec<Event> {
        let agent = self.agent(session);
        let mut out = self.close_requests(|r| r.session == session);
        for mut tool in self.tools.extract_if(.., |t| t.session == session) {
            tool.call.status = ToolStatus::Cancelled;
            out.push(item(tool.key, agent.clone(), ItemBody::Tool(tool.call)));
        }
        out
    }

    fn agent(&self, session: &str) -> Option<String> {
        (session != self.root).then(|| session.to_string())
    }

    fn is_active(&self, child: &str) -> bool {
        self.children
            .get(child)
            .is_some_and(|c| c.status.is_active())
    }

    /// Announce a subagent the first time its session appears.
    fn announce(&mut self, session: &str, parent: Option<&str>) -> Vec<Event> {
        if session == self.root || self.children.contains_key(session) {
            return vec![];
        }
        let mut out = parent.map_or(vec![], |p| self.announce(p, None));
        let child = Child {
            parent: parent.and_then(|p| self.agent(p)),
            name: None,
            task: None,
            model: None,
            status: AgentStatus::Starting,
        };
        self.children.insert(session.to_string(), child);
        out.extend(self.subagent(session));
        out
    }

    /// Change what is known about a subagent and report it if that is news.
    fn describe(&mut self, session: &str, change: impl Fn(&mut Child)) -> Option<Event> {
        let child = self.children.get_mut(session)?;
        let before = (child.name.clone(), child.task.clone(), child.model.clone());
        change(child);
        let changed = before != (child.name.clone(), child.task.clone(), child.model.clone());
        changed.then(|| self.subagent(session)).flatten()
    }

    fn set_status(&mut self, session: &str, status: AgentStatus) -> Vec<Event> {
        let mut out = match status.is_active() {
            true => vec![],
            false => self.close_items(session),
        };
        if let Some(child) = self.children.get_mut(session) {
            child.status = status;
        }
        out.extend(self.subagent(session));
        out
    }

    fn subagent(&self, session: &str) -> Option<Event> {
        let child = self.children.get(session)?.clone();
        Some(Event::Subagent {
            key: session.to_string(),
            parent: child.parent,
            name: child.name,
            task: child.task,
            model: child.model,
            status: child.status,
        })
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn set(field: &mut Option<String>, value: &Value) {
    if let Some(value) = text(value) {
        *field = Some(value);
    }
}

fn fallback_key(session: &str, event: &Value) -> String {
    format!("{session}:{}", event["seq"])
}

fn item(key: String, agent: Option<String>, body: ItemBody) -> Event {
    Event::Item {
        key,
        agent,
        body,
        streaming: false,
    }
}

pub fn notice(key: String, agent: Option<String>, level: NoticeLevel, text: String) -> Event {
    item(key, agent, ItemBody::Notice { level, text })
}

fn outcome(reason: &Value) -> TurnOutcome {
    let failed = |message: String| TurnOutcome::Failed { message };
    match reason["kind"].as_str().unwrap_or_default() {
        "completed" | "max-tokens" | "forked" => TurnOutcome::Completed,
        "aborted" | "interrupted" => TurnOutcome::Interrupted,
        "error" => {
            let error = &reason["error"];
            let message = text(&error["message"]).unwrap_or("dsh gave no reason".into());
            match error["code"].as_str().unwrap_or_default() {
                "QUOTA" | "ACCOUNT_QUOTA" | "RATE_LIMIT" => TurnOutcome::LimitReached { message },
                "MISSING_CREDENTIAL"
                | "INVALID_CREDENTIAL"
                | "AUTH"
                | "ACCOUNT_SIGN_IN_REQUIRED"
                | "ACCOUNT_TOKEN_INVALID" => failed(format!("{message}. {}", super::SIGN_IN)),
                _ => failed(message),
            }
        }
        other => failed(format!("dsh ended the turn: {other}")),
    }
}

fn status_of(outcome: &TurnOutcome) -> AgentStatus {
    match outcome {
        TurnOutcome::Completed => AgentStatus::Done,
        TurnOutcome::Interrupted => AgentStatus::Stopped,
        TurnOutcome::LimitReached { .. } | TurnOutcome::Failed { .. } => AgentStatus::Failed,
    }
}

/// dsh reports each model call once, with input that already excludes cached tokens.
fn usage(
    key: String,
    agent: Option<String>,
    provider: &Value,
    model: &Value,
    usage: &Value,
) -> Option<Event> {
    usage.as_object()?;
    let count = |name: &str| usage[name].as_u64().unwrap_or(0);
    Some(Event::Usage {
        key,
        agent,
        model: text(model).unwrap_or("unknown".into()),
        tokens: Tokens {
            input: count("inputTokens"),
            cache_read: count("cacheReadTokens"),
            cache_write: count("cacheWriteTokens"),
            output: count("outputTokens"),
            reasoning: count("reasoningTokens"),
        },
        cost: None,
        // An API key is billed per token. How an account sign-in is billed is unknown.
        on_plan: (provider == super::API_KEY_PROVIDER).then_some(false),
    })
}

fn plan_step(todo: &Value) -> PlanStep {
    PlanStep {
        text: text(&todo["content"]).unwrap_or_default(),
        state: match todo["status"].as_str() {
            Some("completed") => StepState::Done,
            Some("in_progress") => StepState::Active,
            _ => StepState::Pending,
        },
    }
}

fn question(q: &Value) -> Question {
    let asked = text(&q["question"]).unwrap_or_default();
    Question {
        key: text(&q["id"]).unwrap_or_default(),
        header: text(&q["header"]),
        // A plan review carries the whole plan here.
        text: match q["detail"].as_str() {
            Some(detail) => format!("{detail}\n\n{asked}"),
            None => asked,
        },
        options: list(&q["options"])
            .iter()
            .map(|o| Choice {
                label: text(&o["label"]).unwrap_or_default(),
                detail: text(&o["description"]),
            })
            .collect(),
        multi: q["multiSelect"] == true,
        free_text: true,
        secret: false,
    }
}

/// dsh rejects the whole reply unless every question is answered exactly once.
fn reply_to((id, labels): &(String, Vec<String>), answers: &[(String, Vec<String>)]) -> Value {
    let given = answers.iter().find(|(key, _)| key == id);
    let given = given.map_or(&[][..], |(_, values)| values);
    let (selected, custom): (Vec<&String>, Vec<&String>) =
        given.iter().partition(|v| labels.contains(v));
    let mut reply = json!({"id": id, "selected": selected});
    if !custom.is_empty() {
        let lines: Vec<&str> = custom.iter().map(|s| s.as_str()).collect();
        reply["custom"] = json!(lines.join("\n"));
    }
    reply
}

fn class(tool: &str) -> ToolClass {
    match tool {
        "bash" | "pwsh" => ToolClass::Command,
        "read" | "read_image" => ToolClass::Read,
        "write" | "edit" | "apply_patch" => ToolClass::Edit,
        "glob" | "grep" => ToolClass::Search,
        "web_search" | "web_fetch" => ToolClass::Web,
        "subagent" | "subagent_fork" | "workflow" | "send_message" | "wait_agent"
        | "list_agents" => ToolClass::Agent,
        t if t.starts_with("mcp__") || t.contains("_mcp_resource") => ToolClass::Mcp,
        _ => ToolClass::Other,
    }
}

fn title(tool: &str, input: &Value, cwd: &Path) -> String {
    let arg = |name: &str| input[name].as_str().unwrap_or_default().to_string();
    let title = match tool {
        "bash" | "pwsh" => arg("command"),
        "read" | "read_image" | "write" | "edit" => relative(&arg("file_path"), cwd),
        "apply_patch" => patched_files(&arg("input"), cwd),
        "glob" | "grep" => match arg("path") {
            path if path.is_empty() => arg("pattern"),
            path => format!("{} in {}", arg("pattern"), relative(&path, cwd)),
        },
        "web_fetch" => arg("url"),
        "web_search" => {
            let queries: Vec<&str> = list(&input["queries"])
                .iter()
                .filter_map(|q| q.as_str().or(q["query"].as_str()))
                .collect();
            queries.join(", ")
        }
        "subagent" | "subagent_fork" => arg("description"),
        "ask_user_question" => text(&input["questions"][0]["question"]).unwrap_or_default(),
        "exit_plan_mode" => "Plan ready for review".into(),
        "skill" => arg("name"),
        _ => match tool.strip_prefix("mcp__") {
            Some(name) => name.replacen("__", ": ", 1),
            None => String::new(),
        },
    };
    let title = one_line(&title, TITLE);
    if title.is_empty() {
        return tool.replace('_', " ");
    }
    title
}

fn relative(path: &str, cwd: &Path) -> String {
    match Path::new(path).strip_prefix(cwd) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => path.to_string(),
    }
}

fn patched_files(patch: &str, cwd: &Path) -> String {
    let files: Vec<String> = patch
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("*** ")?;
            let kinds = ["Update File: ", "Add File: ", "Delete File: "];
            kinds.iter().find_map(|k| rest.strip_prefix(k))
        })
        .map(|path| relative(path.trim(), cwd))
        .collect();
    files.join(", ")
}

fn output(content: &Value) -> String {
    let blocks = list(content)
        .iter()
        .map(|block| match block["type"].as_str() {
            Some("text") => text(&block["text"]).unwrap_or_default(),
            other => format!("[{}]", other.unwrap_or("content")),
        });
    blocks.collect::<Vec<_>>().join("\n")
}

/// dsh calls a command that ran a success whatever it returned, and puts the code
/// in a last line of the output.
fn read_exit_code(call: &mut ToolCall) {
    let last = call.output.lines().next_back().unwrap_or_default();
    let code = last
        .strip_prefix("[exit code: ")
        .and_then(|l| l.strip_suffix(']')?.parse().ok());
    if let Some(code) = code {
        let keep = call.output.len() - last.len();
        call.output.truncate(keep);
        call.output
            .truncate(call.output.trim_end_matches('\n').len());
        call.exit_code = Some(code);
        call.status = ToolStatus::Failed;
    } else if last.starts_with("[killed by signal") || last.starts_with("[timed out") {
        call.status = ToolStatus::Failed;
    } else if !last.starts_with('[') && call.input["run_in_background"] != true {
        call.exit_code = Some(0);
    }
}

/// dsh sends each hunk as its text before and after, context lines in both, without
/// line numbers. The hunk headers are left bare rather than filled with guesses.
fn unified_diff(diffs: &Value) -> Option<String> {
    let mut out = String::new();
    let mut current = None;
    for hunk in list(diffs) {
        let path = hunk["path"].as_str().unwrap_or_default();
        let lines = |side: &str| -> Vec<&str> {
            hunk[side]
                .as_str()
                .map_or(vec![], |t| t.split('\n').collect())
        };
        let (old, new) = (lines("oldText"), lines("newText"));
        let same = |(a, b): &(&&str, &&str)| a == b;
        let head = old.iter().zip(&new).take_while(same).count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(new[head..].iter().rev())
            .take_while(same)
            .count();
        if current != Some(path) {
            let before = if old.is_empty() { "/dev/null" } else { path };
            out += &format!("--- {before}\n+++ {path}\n");
            current = Some(path);
        }
        out += "@@\n";
        let mut push = |sign: char, lines: &[&str]| {
            for line in lines {
                out.push(sign);
                out += line;
                out.push('\n');
            }
        };
        push(' ', &old[..head]);
        push('-', &old[head..old.len() - tail]);
        push('+', &new[head..new.len() - tail]);
        push(' ', &old[old.len() - tail..]);
    }
    (!out.is_empty()).then_some(out)
}
