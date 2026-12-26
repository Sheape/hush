//! `codex app-server` messages to events.

use super::{
    limits::Limits,
    requests::{self, Reply},
    tools,
};
use crate::{Event, PlanLimits, TurnOutcome};
use hush_core::{
    agent::AgentStatus,
    harness::Permission,
    request::{Answer, RequestBody},
    transcript::{ItemBody, NoticeLevel, PlanStep, StepState, ToolStatus},
    usage::{ContextUse, Tokens},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
};

/// Follows one connection. It must see the messages hush sends as well, through
/// [`Decoder::sent`], because responses carry only an id.
///
/// What it wants said to Codex is left in the public fields for the session to send.
#[derive(Default)]
pub struct Decoder {
    cwd: PathBuf,
    /// MCP servers whose tools run without asking.
    trusted: Vec<String>,
    permission: Permission,

    /// Replies to requests that need no person.
    pub replies: Vec<Value>,
    /// Turns to interrupt, as thread and turn id.
    pub to_stop: Vec<(String, String)>,
    /// Threads whose background commands are wanted, to find the ones to end.
    pub to_list: BTreeSet<String>,
    /// Commands to end, as thread and process id.
    pub to_end: Vec<(String, String)>,
    /// Input of steers that Codex refused, which would otherwise be lost.
    pub refused: Vec<Value>,
    /// `initialize` was answered.
    pub initialized: bool,
    /// The session cannot go on.
    pub fatal: Option<String>,
    /// Model and effort the thread was opened with.
    pub opened_with: Option<(String, Option<String>)>,

    out: Vec<Event>,
    /// Requests hush sent that have no response yet.
    pending: HashMap<i64, Value>,
    /// The session's own thread. Every other one is a subagent's.
    main: Option<String>,
    in_turn: bool,
    /// The user stopped the work, and nothing has been asked since.
    stopping: bool,
    threads: BTreeMap<String, Thread>,
    items: BTreeMap<String, Open>,
    /// Commands of turns that were stopped. Codex lets them run on until told.
    abandoned: HashSet<String>,
    asked: Vec<Asked>,
    on_plan: Option<bool>,
    limits: Limits,
    shown_limits: Option<PlanLimits>,
    /// When the message at hand was sent, for keys that differ between processes.
    at: i64,
    notices: u32,
}

#[derive(Default)]
struct Thread {
    /// The turn it is running.
    turn: Option<String>,
    /// The user stopped the work before its turn began.
    stopped: bool,
    /// Every turn it has started on this connection.
    turns: HashSet<String>,
    model: Option<String>,
    /// Unused for the main thread.
    subagent: Subagent,
}

#[derive(Default, Clone, PartialEq)]
struct Subagent {
    parent: Option<String>,
    name: Option<String>,
    task: Option<String>,
    status: AgentStatus,
}

/// An item that is still being worked on.
struct Open {
    agent: Option<String>,
    body: ItemBody,
    /// Empty text is not shown until something arrives.
    shown: bool,
    /// The part of a reasoning summary the last delta belonged to.
    part: i64,
}

struct Asked {
    key: String,
    id: Value,
    agent: Option<String>,
    reply: Reply,
}

impl Decoder {
    pub fn new(cwd: PathBuf, trusted: Vec<String>, permission: Permission) -> Self {
        Self {
            cwd,
            trusted,
            permission,
            ..Self::default()
        }
    }

    /// Decode a message from Codex.
    pub fn decode(&mut self, message: &Value) -> Vec<Event> {
        if let Some(at) = message["emittedAtMs"].as_i64() {
            self.at = at;
        }
        // Codex numbers its own requests from 0 too, so only the shape tells a
        // request from a response.
        match (message["method"].as_str(), message.get("id")) {
            (Some(method), Some(id)) => self.request(method, id, &message["params"]),
            (Some(method), None) => self.notification(method, &message["params"]),
            (None, Some(id)) => self.response(id, message),
            (None, None) => tracing::debug!("skipped a message without method and id"),
        }
        std::mem::take(&mut self.out)
    }

    /// Note a message hush sends.
    pub fn sent(&mut self, message: &Value) -> Vec<Event> {
        match (message["method"].as_str(), &message["id"]) {
            (Some(method), Value::Number(id)) => {
                if method == "turn/start" {
                    if std::mem::take(&mut self.stopping) {
                        self.stop_late_starters();
                    }
                    self.start_turn();
                    if let Some(model) = message["params"]["model"].as_str() {
                        self.main_thread().model = Some(model.into());
                    }
                }
                let id = id.as_i64().unwrap_or_default();
                self.pending.insert(id, message.clone());
            }
            (None, id) => self.close_requests(|asked| asked.id == *id),
            _ => {}
        }
        std::mem::take(&mut self.out)
    }

    /// The thread is open, so turns can start.
    pub fn thread(&self) -> Option<&str> {
        self.main.as_deref()
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// The running turn's id, once Codex has said it.
    pub fn turn(&self) -> Option<&str> {
        self.threads.get(self.main.as_ref()?)?.turn.as_deref()
    }

    /// Announce a turn whose prompt has to wait until the thread is open.
    pub fn begin(&mut self) -> Vec<Event> {
        self.start_turn();
        std::mem::take(&mut self.out)
    }

    /// Stop the main turn and every subagent, including those that start late.
    pub fn stop(&mut self) {
        self.stopping = true;
        let running = self.threads.iter();
        self.to_stop
            .extend(running.filter_map(|(id, t)| Some((id.clone(), t.turn.clone()?))));
    }

    /// The reply to send for an answered request, and whether the main agent asked.
    pub fn answer(&self, key: &str, answer: &Answer) -> Option<(Value, bool)> {
        let asked = self.asked.iter().find(|a| a.key == key)?;
        let reply = json!({"id": asked.id, "result": asked.reply.result(answer)});
        Some((reply, asked.agent.is_none()))
    }

    pub fn notice(&mut self, level: NoticeLevel, text: impl Into<String>) -> Vec<Event> {
        self.push_notice(None, level, text.into());
        std::mem::take(&mut self.out)
    }

    /// End the running turn, if there is one.
    pub fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        self.finish_turn(outcome);
        std::mem::take(&mut self.out)
    }

    /// The process is gone. `outcome` is for a turn that was still running.
    pub fn close(&mut self, outcome: TurnOutcome, error: Option<String>) -> Vec<Event> {
        let status = match error {
            Some(_) => AgentStatus::Failed,
            None => AgentStatus::Stopped,
        };
        let children: Vec<_> = self.threads.keys().cloned().collect();
        for id in children {
            self.finish_subagent(&id, status);
        }
        self.finish_turn(outcome);
        self.out.push(Event::Closed { error });
        std::mem::take(&mut self.out)
    }

    fn response(&mut self, id: &Value, message: &Value) {
        let Some(sent) = id.as_i64().and_then(|id| self.pending.remove(&id)) else {
            return tracing::debug!(%id, "skipped a response nobody waits for");
        };
        let result = &message["result"];
        let error = message
            .get("error")
            .map(|e| e["message"].as_str().unwrap_or("unknown error").to_string());
        match (sent["method"].as_str().unwrap_or_default(), error) {
            ("initialize", None) => self.initialized = true,
            ("thread/start" | "thread/resume" | "thread/fork", None) => self.opened(result),
            ("initialize" | "thread/start" | "thread/resume", Some(error)) => {
                if self.main.is_none() {
                    self.fatal = Some(error);
                }
            }
            ("turn/start", None) => {
                let turn = result["turn"]["id"].as_str().map(String::from);
                let in_turn = self.in_turn;
                let main = self.main_thread();
                // The turn may have come and gone before its response.
                let news = turn.filter(|id| in_turn && main.turns.insert(id.clone()));
                if let Some(turn) = news {
                    main.turn = Some(turn);
                    self.stop_if_stopping(self.main.clone());
                }
            }
            ("turn/start", Some(message)) => match self.turn() {
                None => self.finish_turn(TurnOutcome::Failed { message }),
                Some(_) => {
                    let text = format!("Codex did not take the message: {message}");
                    self.push_notice(None, NoticeLevel::Error, text);
                }
            },
            ("turn/steer", Some(error)) => {
                tracing::debug!(error, "steer refused");
                if !self.stopping {
                    self.refused.push(sent["params"]["input"].clone());
                }
            }
            ("account/rateLimits/read", None) => {
                self.limits = Limits::read(result);
                self.show_limits();
            }
            ("thread/backgroundTerminals/list", None) => {
                let thread = sent["params"]["threadId"].as_str().unwrap_or_default();
                for command in tools::list(&result["data"]) {
                    let text = |key: &str| command[key].as_str().unwrap_or_default();
                    if self.abandoned.contains(text("itemId")) {
                        self.to_end.push((thread.into(), text("processId").into()));
                    }
                }
            }
            (method, Some(error)) => tracing::debug!(method, error, "request refused"),
            _ => {}
        }
    }

    fn opened(&mut self, result: &Value) {
        let Some(id) = result["thread"]["id"].as_str() else {
            self.fatal = Some("Codex opened a thread without an id".into());
            return;
        };
        let model = result["model"].as_str().map(String::from);
        self.main = Some(id.into());
        self.main_thread().model = model.clone();
        self.opened_with = model.clone().map(|model| {
            let effort = result["reasoningEffort"].as_str();
            (model, effort.map(Into::into))
        });
        self.out.push(Event::Ready {
            session: Some(id.into()),
            model,
        });
        // An administrator's settings can override what hush asked for.
        if let Some(reviewer) = result["approvalsReviewer"].as_str()
            && reviewer != "user"
        {
            let text = format!(
                "Codex is set up to let {} decide on approvals instead of you",
                reviewer.replace('_', " ")
            );
            self.push_notice(None, NoticeLevel::Warning, text);
        }
    }

    fn notification(&mut self, method: &str, params: &Value) {
        let thread = params["threadId"].as_str().unwrap_or_default();
        match method {
            "turn/started" => {
                let Some(turn) = params["turn"]["id"].as_str() else {
                    return;
                };
                if self.is_main(thread) {
                    self.start_turn();
                } else {
                    self.subagent(thread, |s| s.status = AgentStatus::Working);
                }
                let state = self.threads.entry(thread.into()).or_default();
                state.turns.insert(turn.into());
                // The response may have said so already, and been acted on.
                if state.turn.as_deref() != Some(turn) {
                    state.turn = Some(turn.into());
                    self.stop_if_stopping(Some(thread.into()));
                }
            }
            "turn/completed" => {
                let outcome = outcome(&params["turn"]);
                if self.is_main(thread) {
                    self.finish_turn(outcome);
                } else {
                    let status = match outcome {
                        TurnOutcome::Completed => AgentStatus::Done,
                        TurnOutcome::Interrupted => AgentStatus::Stopped,
                        _ => AgentStatus::Failed,
                    };
                    self.finish_subagent(thread, status);
                }
            }
            "item/started" => self.item(thread, &params["item"], true),
            "item/completed" => self.item(thread, &params["item"], false),
            "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/commandExecution/outputDelta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => self.delta(params),
            "turn/plan/updated" => self.plan(thread, params),
            "thread/tokenUsage/updated" => self.usage(thread, params),
            "serverRequest/resolved" => {
                self.close_requests(|asked| asked.id == params["requestId"]);
            }
            "account/rateLimits/updated" => {
                self.limits.update(&params["rateLimits"]);
                self.show_limits();
            }
            "account/updated" => {
                self.on_plan = match params["authMode"].as_str() {
                    Some("chatgpt") => Some(true),
                    Some("apikey") => Some(false),
                    _ => None,
                };
            }
            "model/rerouted" => {
                let text = |key: &str| params[key].as_str().unwrap_or("another model");
                let (from, to) = (text("fromModel"), text("toModel"));
                if let Some(state) = self.threads.get_mut(thread) {
                    state.model = Some(to.into());
                }
                let text = format!("Codex switched from {from} to {to}");
                self.thread_notice(thread, NoticeLevel::Warning, text);
            }
            "warning" | "configWarning" => {
                let text = params["message"].as_str().or(params["summary"].as_str());
                let text = text.unwrap_or_default().to_string();
                self.thread_notice(thread, NoticeLevel::Warning, text);
            }
            // The error that ends a turn comes again with `turn/completed`.
            "error" if params["willRetry"] == true => {
                let text = params["error"]["message"].as_str().unwrap_or("error");
                let text = format!("{text} (Codex is trying again)");
                self.thread_notice(thread, NoticeLevel::Warning, text);
            }
            "mcpServer/startupStatus/updated" if params["status"] == "failed" => {
                let name = params["name"].as_str().unwrap_or_default();
                let error = params["error"].as_str().unwrap_or("unknown error");
                let text = format!("MCP server {name} did not start: {error}");
                self.push_notice(None, NoticeLevel::Warning, text);
            }
            _ => tracing::debug!(method, "skipped a notification"),
        }
    }

    fn request(&mut self, method: &str, id: &Value, params: &Value) {
        let item = params["itemId"].as_str().and_then(|id| self.items.get(id));
        let call = match item.map(|open| &open.body) {
            Some(ItemBody::Tool(call)) => Some(call),
            _ => None,
        };
        let Some((body, reply)) = requests::read(method, params, call, &self.cwd) else {
            tracing::debug!(method, "refused a request hush does not know");
            let error = json!({"code": -32601, "message": "not supported by hush"});
            self.replies.push(json!({"id": id, "error": error}));
            return;
        };
        let call = call.filter(|_| matches!(body, RequestBody::Approval { .. }));
        let call = call.map(|call| call.call_id.clone());
        if let Some(answer) = self.automatic(&reply, params) {
            let result = reply.result(&answer);
            self.replies.push(json!({"id": id, "result": result}));
            return;
        }
        let thread = params["threadId"].as_str().unwrap_or_default();
        let agent = self.agent(thread);
        // Ids start over with every process.
        let turn = params["turnId"].as_str().unwrap_or(thread);
        let key = format!("{turn}/{id}");
        self.asked.push(Asked {
            key: key.clone(),
            id: id.clone(),
            agent: agent.clone(),
            reply,
        });
        self.out.push(Event::Request {
            key,
            agent,
            call,
            body,
        });
    }

    /// The answer to a request that the session's permission already settles. Codex can
    /// only be told to never ask in a way that also refuses every MCP tool, so it is
    /// left to ask.
    fn automatic(&self, reply: &Reply, params: &Value) -> Option<Answer> {
        let server = params["serverName"].as_str();
        let trusted = self.trusted.iter().any(|t| server == Some(t));
        let is_tool = matches!(reply, Reply::McpTool { .. });
        let is_guarded = matches!(reply, Reply::Decision | Reply::Permissions(_));
        match self.permission {
            _ if is_tool && trusted => Some(Answer::Allow { always: false }),
            Permission::Full if is_tool || is_guarded => Some(Answer::Allow { always: false }),
            Permission::Plan if is_guarded => Some(Answer::Deny { reason: None }),
            _ => None,
        }
    }

    fn item(&mut self, thread: &str, item: &Value, started: bool) {
        let (Some(kind), Some(id)) = (item["type"].as_str(), item["id"].as_str()) else {
            return;
        };
        let agent = self.agent(thread);
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
        let body = match kind {
            // hush stores the prompts it sends. A subagent's is its task.
            "userMessage" => {
                if agent.is_some() && !started {
                    let parts = tools::list(&item["content"]).iter();
                    let task: Vec<_> = parts.filter_map(|p| p["text"].as_str()).collect();
                    let task = Some(task.join("\n")).filter(|t| !t.is_empty());
                    self.subagent(thread, |s| s.task = s.task.take().or(task));
                }
                return;
            }
            "agentMessage" | "plan" => ItemBody::Text { text: text("text") },
            "reasoning" => {
                let parts = |key: &str| {
                    let parts = tools::list(&item[key]).iter().filter_map(Value::as_str);
                    parts.collect::<Vec<_>>().join("\n\n")
                };
                let summary = parts("summary");
                ItemBody::Reasoning {
                    text: match summary.is_empty() {
                        true => parts("content"),
                        false => summary,
                    },
                }
            }
            "contextCompaction" => {
                if !started {
                    let text = "Codex summarised the conversation to free up context".into();
                    self.push_notice(agent, NoticeLevel::Info, text);
                }
                return;
            }
            "subAgentActivity" => return self.activity(thread, item),
            _ => match tools::call(item, &self.cwd) {
                Some(mut call) => {
                    // Not every kind of item has a status that says so.
                    if started {
                        call.status = ToolStatus::Running;
                    } else if call.status == ToolStatus::Running {
                        call.status = ToolStatus::Ok;
                    }
                    if !started && self.abandoned.remove(id) {
                        call.status = ToolStatus::Cancelled;
                    }
                    ItemBody::Tool(call)
                }
                None => return tracing::debug!(kind, "skipped an item"),
            },
        };
        if kind == "collabAgentToolCall" {
            self.collaboration(thread, item);
        }
        let shown = match &body {
            ItemBody::Text { text } | ItemBody::Reasoning { text } => !text.is_empty(),
            _ => true,
        };
        let before = self.items.remove(id);
        if shown || before.is_some_and(|open| open.shown) {
            self.out.push(Event::Item {
                key: id.into(),
                agent: agent.clone(),
                body: body.clone(),
                streaming: started,
            });
        }
        if started {
            let open = Open {
                agent,
                body,
                shown,
                part: 0,
            };
            self.items.insert(id.into(), open);
        }
    }

    fn delta(&mut self, params: &Value) {
        let key = params["itemId"].as_str().unwrap_or_default();
        let (Some(open), Some(delta)) = (self.items.get_mut(key), params["delta"].as_str()) else {
            return;
        };
        let Some(text) = open.body.stream_text_mut() else {
            return;
        };
        let part = params["summaryIndex"].as_i64().unwrap_or(0);
        let new_part = part != std::mem::replace(&mut open.part, part) && !text.is_empty();
        let delta = format!("{}{delta}", if new_part { "\n\n" } else { "" });
        text.push_str(&delta);
        let key = key.to_string();
        self.out.push(if std::mem::replace(&mut open.shown, true) {
            Event::Delta { key, text: delta }
        } else {
            Event::Item {
                key,
                agent: open.agent.clone(),
                body: open.body.clone(),
                streaming: true,
            }
        });
    }

    fn plan(&mut self, thread: &str, params: &Value) {
        let steps = tools::list(&params["plan"]).iter().map(|s| PlanStep {
            text: s["step"].as_str().unwrap_or_default().into(),
            state: match s["status"].as_str() {
                Some("completed") => StepState::Done,
                Some("inProgress") => StepState::Active,
                _ => StepState::Pending,
            },
        });
        let body = ItemBody::Plan {
            steps: steps.collect(),
        };
        let agent = self.agent(thread);
        self.out.push(Event::Item {
            key: format!("plan/{}", params["turnId"].as_str().unwrap_or(thread)),
            agent,
            body,
            streaming: false,
        });
    }

    /// `last` is the newest model response and `total` the thread so far, which tells
    /// two responses of a turn apart.
    fn usage(&mut self, thread: &str, params: &Value) {
        if !self.threads.contains_key(thread) {
            return;
        }
        let (usage, turn) = (&params["tokenUsage"], params["turnId"].as_str());
        let last = |key: &str| usage["last"][key].as_u64().unwrap_or(0);
        let agent = self.agent(thread);
        if last("totalTokens") > 0 {
            self.out.push(Event::Context {
                agent: agent.clone(),
                context: ContextUse {
                    used: last("totalTokens"),
                    window: usage["modelContextWindow"].as_u64(),
                },
            });
        }
        let (cache_read, cache_write) = (last("cachedInputTokens"), last("cacheWriteInputTokens"));
        let input = last("inputTokens");
        let tokens = Tokens {
            input: input.saturating_sub(cache_read + cache_write),
            cache_read,
            cache_write,
            output: last("outputTokens"),
            reasoning: last("reasoningOutputTokens"),
        };
        // Opening a resumed or forked thread repeats the last count of a turn that ran
        // earlier. Only turns seen to start on this very thread are counted.
        let state = &self.threads[thread];
        let Some(turn) = turn.filter(|t| state.turns.contains(*t)) else {
            return;
        };
        // After compaction only the new context size is known, not what it took.
        if tokens.total() == 0 {
            return;
        }
        // A subagent runs its parent's model unless Codex says otherwise.
        let main = self.main.as_ref().and_then(|m| self.threads.get(m));
        let model = state.model.as_ref();
        let model = model.or(main.and_then(|m| m.model.as_ref()));
        self.out.push(Event::Usage {
            key: format!("{turn}/{}", usage["total"]["totalTokens"]),
            agent,
            model: model.cloned().unwrap_or_else(|| "unknown".into()),
            tokens,
            cost: None,
            on_plan: self.on_plan,
        });
    }

    fn show_limits(&mut self) {
        let limits = self.limits.plan_limits();
        if !limits.windows.is_empty() && self.shown_limits.as_ref() != Some(&limits) {
            self.shown_limits = Some(limits.clone());
            self.out.push(Event::Limits(limits));
        }
    }

    /// How most models report subagents.
    fn activity(&mut self, thread: &str, item: &Value) {
        let Some(id) = item["agentThreadId"].as_str() else {
            return;
        };
        let parent = self.agent(thread);
        let status = match item["kind"].as_str() {
            Some("completed") => AgentStatus::Done,
            Some("interrupted") => AgentStatus::Stopped,
            _ => {
                let name = item["agentPath"]
                    .as_str()
                    .and_then(|p| p.rsplit('/').next());
                let name = name.filter(|n| !n.is_empty()).map(|n| n.replace('_', " "));
                self.introduce(id, parent, name, None, item["model"].as_str());
                return;
            }
        };
        if self.threads.contains_key(id) {
            self.finish_subagent(id, status);
        }
    }

    /// How older models report them.
    fn collaboration(&mut self, thread: &str, item: &Value) {
        if item["tool"] == "spawnAgent" {
            let parent = self.agent(thread);
            let model = item["model"].as_str().filter(|m| !m.is_empty());
            for id in tools::list(&item["receiverThreadIds"]) {
                let task = item["prompt"].as_str().map(String::from);
                let id = id.as_str().unwrap_or_default();
                self.introduce(id, parent.clone(), None, task, model);
            }
        }
        for (id, state) in item["agentsStates"].as_object().into_iter().flatten() {
            let status = match state["status"].as_str() {
                Some("completed") => AgentStatus::Done,
                Some("errored") => AgentStatus::Failed,
                Some("interrupted" | "shutdown") => AgentStatus::Stopped,
                // Its own thread says when it works.
                _ => continue,
            };
            self.finish_subagent(id, status);
        }
    }

    fn introduce(
        &mut self,
        id: &str,
        parent: Option<String>,
        name: Option<String>,
        task: Option<String>,
        model: Option<&str>,
    ) {
        if id.is_empty() || self.is_main(id) {
            return;
        }
        let known = self.threads.contains_key(id);
        let state = self.threads.entry(id.into()).or_default();
        let model_is_news = model.is_some() && state.model.as_deref() != model;
        if let Some(model) = model {
            state.model = Some(model.into());
        }
        let before = state.subagent.clone();
        let subagent = &mut state.subagent;
        subagent.parent = parent.filter(|p| p != id).or(subagent.parent.take());
        subagent.name = name.or(subagent.name.take());
        subagent.task = task.or(subagent.task.take());
        if !known {
            subagent.status = AgentStatus::Starting;
        }
        if !known || model_is_news || before != *subagent {
            self.announce(id);
        }
    }

    /// Change a subagent, making it known first if need be.
    fn subagent(&mut self, id: &str, change: impl FnOnce(&mut Subagent)) {
        let known = self.threads.contains_key(id);
        let state = self.threads.entry(id.into()).or_default();
        if !known {
            state.subagent.status = AgentStatus::Starting;
        }
        let before = state.subagent.clone();
        change(&mut state.subagent);
        if !known || before != state.subagent {
            self.announce(id);
        }
    }

    fn announce(&mut self, id: &str) {
        let state = &self.threads[id];
        let subagent = state.subagent.clone();
        self.out.push(Event::Subagent {
            key: id.into(),
            parent: subagent.parent,
            name: subagent.name,
            task: subagent.task,
            model: state.model.clone(),
            status: subagent.status,
        });
    }

    fn finish_subagent(&mut self, id: &str, status: AgentStatus) {
        let Some(state) = self.threads.get_mut(id) else {
            return;
        };
        if self.main.as_deref() == Some(id) || !state.subagent.status.is_active() {
            return;
        }
        state.turn = None;
        let stopped = status == AgentStatus::Stopped;
        self.close_open(stopped, |agent, _| agent.as_deref() == Some(id));
        self.subagent(id, |s| s.status = status);
    }

    /// `None` for the main thread, else the subagent's key. An unknown thread is a
    /// subagent whose introduction is still to come, or never does.
    fn agent(&mut self, thread: &str) -> Option<String> {
        if thread.is_empty() || self.main.is_none() || self.is_main(thread) {
            return None;
        }
        self.subagent(thread, |_| {});
        Some(thread.into())
    }

    fn is_main(&self, thread: &str) -> bool {
        self.main.as_deref() == Some(thread)
    }

    fn main_thread(&mut self) -> &mut Thread {
        let id = self.main.clone().unwrap_or_default();
        self.threads.entry(id).or_default()
    }

    fn stop_if_stopping(&mut self, thread: Option<String>) {
        let Some((id, state)) =
            thread.and_then(|id| Some((id.clone(), self.threads.get_mut(&id)?)))
        else {
            return;
        };
        if let Some(turn) = &state.turn
            && (std::mem::take(&mut state.stopped) || self.stopping)
        {
            self.to_stop.push((id, turn.clone()));
        }
    }

    /// Subagents of stopped work whose turns begin only after the next prompt.
    fn stop_late_starters(&mut self) {
        for (id, state) in &mut self.threads {
            let starting = state.subagent.status == AgentStatus::Starting;
            state.stopped |= starting && self.main.as_ref() != Some(id);
        }
    }

    fn start_turn(&mut self) {
        if !std::mem::replace(&mut self.in_turn, true) {
            self.out.push(Event::TurnStarted);
        }
    }

    fn finish_turn(&mut self, outcome: TurnOutcome) {
        if !self.in_turn {
            return;
        }
        let outcome = match self.stopping {
            true => TurnOutcome::Interrupted,
            false => outcome,
        };
        // Codex sends no `item/completed` for work it abandons. Subagents may go on.
        let stopped = outcome == TurnOutcome::Interrupted;
        self.close_open(stopped, |agent, threads| match agent {
            Some(id) => !threads[id].subagent.status.is_active(),
            None => true,
        });
        if self.main.is_some() {
            self.main_thread().turn = None;
        }
        self.in_turn = false;
        self.out.push(Event::TurnEnded(outcome));
    }

    /// Close the items and requests of the agents `of` picks. `stopped` also ends the
    /// commands behind them; after a normal end they are meant to go on.
    fn close_open(
        &mut self,
        stopped: bool,
        of: impl Fn(&Option<String>, &BTreeMap<String, Thread>) -> bool,
    ) {
        let items = std::mem::take(&mut self.items);
        for (key, mut open) in items {
            if !of(&open.agent, &self.threads) {
                self.items.insert(key, open);
                continue;
            }
            if let ItemBody::Tool(call) = &mut open.body {
                call.status = ToolStatus::Cancelled;
                if stopped && call.name == "commandExecution" {
                    self.abandoned.insert(key.clone());
                    self.to_list
                        .extend(open.agent.clone().or(self.main.clone()));
                }
            }
            if open.shown {
                self.out.push(Event::Item {
                    key,
                    agent: open.agent,
                    body: open.body,
                    streaming: false,
                });
            }
        }
        let asked = std::mem::take(&mut self.asked);
        for request in asked {
            if of(&request.agent, &self.threads) {
                self.out.push(Event::RequestClosed { key: request.key });
            } else {
                self.asked.push(request);
            }
        }
    }

    fn close_requests(&mut self, which: impl Fn(&Asked) -> bool) {
        for asked in self.asked.extract_if(.., |a| which(a)) {
            self.out.push(Event::RequestClosed { key: asked.key });
        }
    }

    /// A notice about a thread, if it is one that hush shows.
    fn thread_notice(&mut self, thread: &str, level: NoticeLevel, text: String) {
        let known = self.threads.contains_key(thread) && !self.is_main(thread);
        self.push_notice(known.then(|| thread.into()), level, text);
    }

    fn push_notice(&mut self, agent: Option<String>, level: NoticeLevel, text: String) {
        self.notices += 1;
        self.out.push(Event::Item {
            key: format!("notice/{}/{}", self.at, self.notices),
            agent,
            body: ItemBody::Notice { level, text },
            streaming: false,
        });
    }
}

fn outcome(turn: &Value) -> TurnOutcome {
    match turn["status"].as_str() {
        Some("completed") => return TurnOutcome::Completed,
        Some("interrupted") => return TurnOutcome::Interrupted,
        _ => {}
    }
    let error = &turn["error"];
    let message = error["message"].as_str().unwrap_or("Codex gave no reason");
    let message = message.to_string();
    match error["codexErrorInfo"].as_str() {
        Some(kind) if kind.ends_with("LimitExceeded") || kind == "sessionBudgetExceeded" => {
            TurnOutcome::LimitReached { message }
        }
        Some("unauthorized") => TurnOutcome::Failed {
            message: format!("{message} Run `codex login` in a terminal."),
        },
        _ => TurnOutcome::Failed { message },
    }
}
