//! Turns pi's RPC messages into [`Event`]s and decides what to send back.

use super::provider;
use crate::{Event, TurnOutcome, approval, prompt::one_line};
use hush_core::{
    request::{Answer, Choice, Question, RequestBody},
    transcript::{ItemBody, NoticeLevel, ToolCall, ToolClass, ToolStatus},
    usage::{ContextUse, Cost, CostBasis, Tokens},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

/// Title of the approval dialogs that `extension.ts` raises.
const APPROVAL: &str = "hush:approval";
/// Status key under which `extension.ts` says which permission it enforces.
const GATE: &str = "hush:gate";
/// How long [`Decoder::grants`] lasts.
const SESSION: &str = "in this session";

/// Pure: messages for pi collect in [`Decoder::outbox`].
#[derive(Debug, Default)]
pub struct Decoder {
    pub read: Option<approval::Read>,
    cwd: PathBuf,
    /// To be sent to pi after each call.
    pub outbox: Vec<Value>,
    /// Dialogs that pi gives up on by itself, without saying so.
    pub expiring: Vec<(String, Duration)>,

    pub state: State,
    session_announced: Option<(String, Option<String>)>,
    /// Whether each provider seen so far is paid through a plan.
    plans: HashMap<String, Option<bool>>,

    turn: Turn,
    /// Start time of the message being streamed, which names it.
    message: u64,
    blocks: BTreeMap<u64, Block>,
    /// Blocks of this message already reported in full.
    done: HashSet<u64>,
    tools: HashMap<String, ToolCall>,
    dialogs: HashMap<String, Dialog>,
    /// Calls the user allowed for the rest of the session.
    grants: HashSet<String>,
    notices: u64,
}

/// What pi last said about itself.
#[derive(Debug, Default, Clone)]
pub struct State {
    pub provider: Option<String>,
    /// `provider/id`, the form pi's command line takes.
    pub model: Option<String>,
    pub thinking: Option<String>,
    window: Option<u64>,
    session: Option<String>,
    /// pi writes the session file with the first reply; before that the id cannot be
    /// resumed.
    saved: bool,
    /// The permission `extension.ts` enforces, once it has said so.
    pub gate: Option<String>,
}

#[derive(Debug, Default)]
struct Turn {
    open: bool,
    /// A prompt was sent and pi has not said what it did with it.
    unanswered: bool,
    /// pi is at work and will report `agent_settled`.
    running: bool,
    interrupted: bool,
    /// Why the last model call failed. A successful retry clears it.
    failure: Option<String>,
    /// Why hush stopped the turn itself.
    refused: Option<String>,
}

#[derive(Debug)]
struct Block {
    text: String,
    reasoning: bool,
}

#[derive(Debug)]
enum Dialog {
    Approval { grant: String, tool: String },
    Confirm,
    Select,
    Text,
}

impl Decoder {
    pub fn new(cwd: &Path) -> Self {
        Self {
            cwd: cwd.into(),
            ..Self::default()
        }
    }

    pub fn in_turn(&self) -> bool {
        self.turn.open
    }

    pub fn is_asking(&self) -> bool {
        !self.dialogs.is_empty()
    }

    /// hush is about to send a prompt.
    pub fn start_turn(&mut self) -> Vec<Event> {
        if self.turn.open {
            return vec![];
        }
        self.turn = Turn {
            open: true,
            ..Turn::default()
        };
        vec![Event::TurnStarted]
    }

    pub fn prompt(&mut self, text: &str, images: Vec<Value>) {
        self.turn.unanswered = true;
        // pi lists its terminal's `/compact` among no commands, so it needs translating.
        let compact = text.trim().strip_prefix("/compact");
        if let Some(rest) = compact.filter(|r| r.is_empty() || r.starts_with(char::is_whitespace)) {
            let mut message = json!({"type": "compact"});
            if !rest.trim().is_empty() {
                message["customInstructions"] = rest.trim().into();
            }
            return self.outbox.push(message);
        }
        // `streamingBehavior` matters only if an extension has just started a run.
        let mut message =
            json!({"type": "prompt", "message": text, "streamingBehavior": "followUp"});
        if !images.is_empty() {
            message["images"] = images.into();
        }
        self.outbox.push(message);
    }

    pub fn interrupt(&mut self) {
        if self.turn.open {
            self.turn.interrupted = true;
            self.abort();
        }
    }

    fn abort(&mut self) {
        // Queued messages would otherwise run, or be used up without an answer.
        self.outbox.push(json!({"type": "clear_queue"}));
        self.outbox.push(json!({"type": "abort"}));
    }

    /// Record how `provider` is paid for, and warn about it if need be.
    pub fn signed_in(&mut self, provider: &str, oauth: Option<bool>) -> Vec<Event> {
        self.plans
            .insert(provider.into(), provider::on_plan(provider, oauth));
        let Some(risk) = provider::risk(provider, oauth) else {
            return vec![];
        };
        let level = match risk {
            provider::Risk::Prohibited(_) => NoticeLevel::Error,
            provider::Risk::Unendorsed(_) => NoticeLevel::Warning,
        };
        vec![self.notice(level, risk.text())]
    }

    pub fn knows_provider(&self, provider: &str) -> bool {
        self.plans.contains_key(provider)
    }

    pub fn answer(&mut self, key: &str, answer: &Answer) -> Vec<Event> {
        let Some(dialog) = self.dialogs.remove(key) else {
            return vec![];
        };
        let reply = match (&dialog, answer) {
            (Dialog::Approval { .. } | Dialog::Confirm, _) => {
                json!({"confirmed": matches!(answer, Answer::Allow { .. })})
            }
            (_, Answer::Answers { answers }) => {
                match answers.first().and_then(|(_, values)| values.first()) {
                    Some(value) => json!({"value": value}),
                    None => json!({"cancelled": true}),
                }
            }
            _ => json!({"cancelled": true}),
        };
        self.reply(key, reply);
        if let Dialog::Approval { grant, tool } = dialog {
            match answer {
                Answer::Allow { always: true } => {
                    self.grants.insert(grant);
                }
                // A confirmation carries no text, so the reason follows as a message. pi
                // delivers it with the refused call.
                Answer::Deny {
                    reason: Some(reason),
                } if !reason.trim().is_empty() => self.outbox.push(json!({
                    "type": "steer",
                    "message": format!("The user declined the {tool} call: {reason}"),
                })),
                _ => {}
            }
        }
        vec![Event::RequestClosed { key: key.into() }]
    }

    /// pi stopped waiting for this dialog.
    pub fn expire(&mut self, key: &str) -> Vec<Event> {
        match self.dialogs.remove(key) {
            Some(_) => vec![Event::RequestClosed { key: key.into() }],
            None => vec![],
        }
    }

    fn reply(&mut self, dialog: &str, mut answer: Value) {
        answer["type"] = "extension_ui_response".into();
        answer["id"] = dialog.into();
        self.outbox.push(answer);
    }

    /// Close whatever is open. The only place where turns end.
    pub fn finish(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        let mut events = self.close_blocks();
        for (key, mut call) in std::mem::take(&mut self.tools) {
            call.status = ToolStatus::Cancelled;
            events.push(tool_item(key, call));
        }
        for key in std::mem::take(&mut self.dialogs).into_keys() {
            // An extension may still be waiting, for pi does not cancel dialogs.
            self.reply(&key, json!({"cancelled": true}));
            events.push(Event::RequestClosed { key });
        }
        let turn = std::mem::take(&mut self.turn);
        if turn.open {
            events.push(Event::TurnEnded(match turn.interrupted {
                true => TurnOutcome::Interrupted,
                false => outcome,
            }));
        }
        events
    }

    pub fn notice(&mut self, level: NoticeLevel, text: impl Into<String>) -> Event {
        self.notices += 1;
        Event::Item {
            key: format!("notice-{}", self.notices),
            agent: None,
            body: ItemBody::Notice {
                level,
                text: text.into(),
            },
            streaming: false,
        }
    }

    pub fn decode(&mut self, message: &Value) -> Vec<Event> {
        match str(message, "type") {
            "response" => self.response(message),
            "agent_start" => {
                let events = self.start_turn();
                self.turn.running = true;
                events
            }
            "agent_settled" => self.settled(message["aborted"] == true),
            "message_start" => self.message_start(&message["message"]),
            "message_update" => self.message_update(&message["assistantMessageEvent"]),
            "message_end" => self.message_end(&message["message"]),
            "tool_execution_start" => self.tool_start(message),
            "tool_execution_update" => self.tool_update(message),
            "tool_execution_end" => self.tool_end(message),
            "compaction_end" => self.compacted(message),
            "auto_retry_start" => {
                let text = format!(
                    "The provider failed ({}). pi tries again in {} s, attempt {} of {}.",
                    one_line(str(message, "errorMessage"), 200),
                    message["delayMs"].as_u64().unwrap_or(0).div_ceil(1000),
                    message["attempt"],
                    message["maxAttempts"],
                );
                vec![self.notice(NoticeLevel::Warning, text)]
            }
            "extension_ui_request" => self.ui_request(message),
            "extension_error" => {
                let path = Path::new(str(message, "extensionPath"));
                let name = path.file_name().unwrap_or(path.as_os_str());
                let error = one_line(str(message, "error"), 300);
                let text = format!("The pi extension {} failed: {error}", name.display());
                vec![self.notice(NoticeLevel::Warning, text)]
            }
            // Repeats of the above, or of no interest.
            "turn_start" | "turn_end" | "agent_end" | "queue_update" | "compaction_start" => vec![],
            other => {
                tracing::debug!(kind = other, "skipped a pi message");
                vec![]
            }
        }
    }

    fn response(&mut self, message: &Value) -> Vec<Event> {
        let ok = message["success"] == true;
        let data = &message["data"];
        let error = || one_line(str(message, "error"), 500);
        match str(message, "command") {
            "prompt" => {
                self.turn.unanswered = false;
                match str(data, "disposition") {
                    _ if !ok => return self.finish_unless_running(failed(error())),
                    // An extension's command dealt with it, and pi may stay idle. It may
                    // also have switched the session.
                    "handled" => {
                        self.outbox.push(json!({"type": "get_state"}));
                        return self.finish_unless_running(TurnOutcome::Completed);
                    }
                    _ => {}
                }
                self.turn.running = true;
                if self.turn.interrupted {
                    // The earlier abort found nothing to stop.
                    self.abort();
                }
            }
            "compact" => {
                self.turn.unanswered = false;
                let outcome = if ok {
                    TurnOutcome::Completed
                } else {
                    failed(error())
                };
                return self.finish_unless_running(outcome);
            }
            "steer" if !ok => {
                let text = format!("pi did not take the message: {}", error());
                return vec![self.notice(NoticeLevel::Warning, text)];
            }
            "clear_queue" => {
                let queues = [&data["steering"], &data["followUp"]];
                let lost: Vec<_> = queues
                    .iter()
                    .flat_map(|q| q.as_array().into_iter().flatten())
                    .filter_map(Value::as_str)
                    .collect();
                if !lost.is_empty() {
                    let text = format!("Not delivered: {}", lost.join("\n"));
                    return vec![self.notice(NoticeLevel::Info, text)];
                }
            }
            "get_state" if ok => return self.new_state(data),
            command if !ok => tracing::debug!(command, "pi refused a command"),
            _ => {}
        }
        vec![]
    }

    fn finish_unless_running(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        if self.turn.running {
            return vec![];
        }
        self.finish(outcome)
    }

    fn settled(&mut self, aborted: bool) -> Vec<Event> {
        // Extensions can switch sessions without an event.
        self.outbox.push(json!({"type": "get_state"}));
        let turn = &mut self.turn;
        if turn.unanswered {
            // A run that an extension had started. The prompt's own follows.
            (turn.running, turn.failure, turn.refused) = (false, None, None);
            return vec![];
        }
        let outcome = if let Some(message) = turn.refused.take() {
            failed(message)
        } else if aborted {
            TurnOutcome::Interrupted
        } else if let Some(message) = turn.failure.take() {
            if is_limit(&message) {
                TurnOutcome::LimitReached { message }
            } else {
                failed(message)
            }
        } else {
            TurnOutcome::Completed
        };
        self.finish(outcome)
    }

    fn new_state(&mut self, data: &Value) -> Vec<Event> {
        let model = &data["model"];
        let provider = model["provider"].as_str();
        self.state.provider = provider.map(Into::into);
        self.state.model = provider
            .zip(model["id"].as_str())
            .map(|(p, id)| format!("{p}/{id}"));
        self.state.window = model["contextWindow"].as_u64();
        self.state.thinking = data["thinkingLevel"].as_str().map(Into::into);
        self.state.session = data["sessionId"].as_str().map(Into::into);
        self.state.saved = data["messageCount"].as_u64() > Some(0);
        self.announce()
    }

    /// `Ready`, if the session or model is news.
    fn announce(&mut self) -> Vec<Event> {
        let session = self.state.session.clone().filter(|_| self.state.saved);
        let model = self.state.model.clone();
        let news = Some((session.clone().unwrap_or_default(), model.clone()));
        if self.session_announced == news {
            return vec![];
        }
        self.session_announced = news;
        vec![Event::Ready { session, model }]
    }

    fn message_start(&mut self, message: &Value) -> Vec<Event> {
        if str(message, "role") != "assistant" {
            return vec![];
        }
        self.message = message["timestamp"].as_u64().unwrap_or(self.message + 1);
        self.done.clear();
        self.turn.failure = None;
        // A virtual model can route to a provider hush did not see when it checked.
        if let Some(risk @ provider::Risk::Prohibited(_)) =
            provider::risk(str(message, "provider"), None)
            && self.turn.refused.is_none()
        {
            self.turn.refused = Some(risk.text().into());
            self.abort();
        }
        vec![]
    }

    fn message_update(&mut self, update: &Value) -> Vec<Event> {
        let index = update["contentIndex"].as_u64().unwrap_or(0);
        let kind = str(update, "type");
        let reasoning = kind.starts_with("thinking");
        match kind {
            "text_delta" | "thinking_delta" => {
                let delta = str(update, "delta");
                if delta.is_empty() {
                    return vec![];
                }
                let key = self.block_key(index);
                let is_new = !self.blocks.contains_key(&index);
                let block = self.blocks.entry(index).or_insert(Block {
                    text: String::new(),
                    reasoning,
                });
                block.text.push_str(delta);
                let mut events = vec![];
                if is_new {
                    events.push(text_item(key.clone(), String::new(), reasoning, true));
                }
                events.push(Event::Delta {
                    key,
                    text: delta.into(),
                });
                events
            }
            "text_end" | "thinking_end" => {
                self.blocks.remove(&index);
                self.done.insert(index);
                let text = str(update, "content");
                if text.is_empty() {
                    return vec![];
                }
                let key = self.block_key(index);
                vec![text_item(key, text.into(), reasoning, false)]
            }
            _ => vec![],
        }
    }

    fn block_key(&self, index: u64) -> String {
        format!("{}.{index}", self.message)
    }

    /// End the streaming blocks as they are.
    fn close_blocks(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.blocks)
            .into_iter()
            .map(|(index, b)| text_item(self.block_key(index), b.text, b.reasoning, false))
            .collect()
    }

    /// Report the text of a finished message that did not arrive as a stream, or
    /// whose stream was cut short.
    fn complete_blocks(&mut self, content: &Value) -> Vec<Event> {
        let mut events = vec![];
        for (index, part) in (0..).zip(content.as_array().into_iter().flatten()) {
            let reasoning = str(part, "type") == "thinking";
            let text = str(part, if reasoning { "thinking" } else { "text" });
            if !text.is_empty() && self.done.insert(index) {
                self.blocks.remove(&index);
                let key = self.block_key(index);
                events.push(text_item(key, text.into(), reasoning, false));
            }
        }
        events.extend(self.close_blocks());
        events
    }

    fn message_end(&mut self, message: &Value) -> Vec<Event> {
        match str(message, "role") {
            "assistant" => {}
            // Model calls a tool made on its own, for example a subagent's.
            "toolResult" => {
                let key = format!("{}/nested", str(message, "toolCallId"));
                return self.usage(key, "unknown", None, &message["usage"]);
            }
            _ => return vec![],
        }
        let mut events = self.complete_blocks(&message["content"]);
        let error = message["errorMessage"].as_str().unwrap_or("unknown error");
        match str(message, "stopReason") {
            "error" => self.turn.failure = Some(one_line(error, 500)),
            "length" => events.push(self.notice(
                NoticeLevel::Warning,
                "The reply was cut off at the model's output limit.",
            )),
            _ => {}
        }
        if !self.state.saved && self.state.session.is_some() {
            self.state.saved = true;
            events.extend(self.announce());
        }
        let provider = str(message, "provider");
        let key = match message["responseId"].as_str() {
            Some(id) => id.into(),
            None => format!("message-{}", self.message),
        };
        let model = format!("{provider}/{}", str(message, "model"));
        let usage = self.usage(key, &model, Some(provider), &message["usage"]);
        if let Some(Event::Usage { tokens, .. }) = usage.first() {
            events.push(self.context(tokens.total()));
        }
        events.extend(usage);
        events
    }

    fn context(&self, used: u64) -> Event {
        Event::Context {
            agent: None,
            context: ContextUse {
                used,
                window: self.state.window,
            },
        }
    }

    /// Failed and aborted calls report zeros, which say nothing.
    fn usage(&self, key: String, model: &str, provider: Option<&str>, usage: &Value) -> Vec<Event> {
        let count = |name: &str| usage[name].as_u64().unwrap_or(0);
        let tokens = Tokens {
            input: count("input"),
            cache_read: count("cacheRead"),
            cache_write: count("cacheWrite"),
            output: count("output"),
            reasoning: count("reasoning"),
        };
        if tokens.total() == 0 {
            return vec![];
        }
        vec![Event::Usage {
            key,
            agent: None,
            model: model.into(),
            tokens,
            // pi reports 0 for models whose price it does not know.
            cost: usage["cost"]["total"]
                .as_f64()
                .filter(|usd| *usd > 0.0)
                .map(|usd| Cost::from_usd(usd, CostBasis::Reported)),
            on_plan: provider.and_then(|p| self.plans.get(p).copied().flatten()),
        }]
    }

    fn compacted(&mut self, message: &Value) -> Vec<Event> {
        let result = &message["result"];
        if let Some(error) = message["errorMessage"].as_str() {
            return vec![self.notice(NoticeLevel::Warning, one_line(error, 300))];
        }
        if !result.is_object() {
            return vec![];
        }
        let before = result["tokensBefore"].as_u64().unwrap_or(0);
        let text = format!("pi summarised the conversation, which had {before} tokens.");
        let mut events = vec![self.notice(NoticeLevel::Info, text)];
        let key = format!("compaction-{}", str(result, "firstKeptEntryId"));
        let model = self.state.model.clone().unwrap_or_default();
        events.extend(self.usage(
            key,
            &model,
            self.state.provider.as_deref(),
            &result["usage"],
        ));
        if let Some(after) = result["estimatedTokensAfter"].as_u64() {
            events.push(self.context(after));
        }
        events
    }

    fn tool_start(&mut self, message: &Value) -> Vec<Event> {
        let name = str(message, "toolName");
        let args = &message["args"];
        let call = ToolCall {
            call_id: str(message, "toolCallId").into(),
            name: name.into(),
            class: classify(name),
            title: title(name, args, &self.cwd),
            input: args.clone(),
            output: String::new(),
            diff: None,
            status: ToolStatus::Running,
            exit_code: None,
        };
        self.tools.insert(call.call_id.clone(), call.clone());
        vec![tool_item(call.call_id.clone(), call)]
    }

    fn tool_update(&mut self, message: &Value) -> Vec<Event> {
        let key = str(message, "toolCallId");
        let output = content_text(&message["partialResult"]["content"]);
        let Some(call) = self.tools.get_mut(key) else {
            return vec![];
        };
        // Each update holds all the output so far, or for long output its tail.
        let event = match output.strip_prefix(call.output.as_str()) {
            Some("") => return vec![],
            Some(more) => Event::Delta {
                key: key.into(),
                text: more.into(),
            },
            None if output.is_empty() => return vec![],
            None => tool_item(
                key.into(),
                ToolCall {
                    output: output.clone(),
                    ..call.clone()
                },
            ),
        };
        call.output = output;
        vec![event]
    }

    fn tool_end(&mut self, message: &Value) -> Vec<Event> {
        let key = str(message, "toolCallId");
        let mut events = vec![];
        if !self.tools.contains_key(key) {
            events.extend(self.tool_start(message));
        }
        let mut call = self.tools.remove(key).expect("inserted above if missing");
        let result = &message["result"];
        call.output = content_text(&result["content"]);
        call.diff = result["details"]["patch"].as_str().map(Into::into);
        call.exit_code = result["structuredContent"]["exit_code"]
            .as_i64()
            .map(|code| code as i32);
        call.status = match message["isError"] == true {
            false => ToolStatus::Ok,
            true if self.turn.interrupted || self.turn.refused.is_some() => ToolStatus::Cancelled,
            true if call.output.starts_with("hush: ") => ToolStatus::Declined,
            true => ToolStatus::Failed,
        };
        events.push(tool_item(key.into(), call));
        events
    }

    fn approval(&self, tool: &str, input: &Value) -> RequestBody {
        let what = title(tool, input, &self.cwd);
        let class = classify(tool);
        if let (ToolClass::Command, Some(command)) = (class, input["command"].as_str()) {
            let notes = [approval::also(input, &["command"])];
            let always = approval::always(&["this exact command".into()], SESSION);
            return approval::command(command, &notes, command, always);
        }
        let title = match class {
            ToolClass::Mcp => what,
            _ if what == tool => what,
            _ => format!("{tool} {what}"),
        };
        // As `grant` has it.
        let call = match tool.starts_with("mcp__") {
            true => format!(
                "every use of {}, whatever it is given",
                approval::code(tool)
            ),
            false => format!("this exact use of {}", approval::code(tool)),
        };
        let always = approval::always(&[call], SESSION);
        let edit = class == ToolClass::Edit;
        let diff = edit.then(|| approval::preview(self.read, &self.cwd, input));
        match diff.flatten() {
            Some(diff) => approval::change(&title, &[], &diff, always),
            None => approval::arguments(&title, &[], input, always),
        }
    }

    fn ui_request(&mut self, message: &Value) -> Vec<Event> {
        let key = str(message, "id").to_string();
        let title = plain(str(message, "title"));
        let text = plain(str(message, "message"));
        let question = |options: Vec<Choice>, free_text| RequestBody::Question {
            questions: vec![Question {
                key: "value".into(),
                header: None,
                text: title.clone(),
                options,
                multi: false,
                free_text,
                secret: false,
            }],
        };
        let mut about = None;
        let (dialog, body) = match str(message, "method") {
            "confirm" if title == APPROVAL => {
                // Not `text`: the user must see control characters that would be run.
                let call: Value = serde_json::from_str(str(message, "message")).unwrap_or_default();
                let (tool, input) = (str(&call, "tool"), &call["input"]);
                // For an MCP tool the grant is the tool itself, as its server was chosen by
                // the user. pi's own tools can do anything, so there it is the exact call.
                let grant = if tool.starts_with("mcp__") {
                    tool.to_string()
                } else {
                    format!("{tool} {input}")
                };
                if self.grants.contains(&grant) {
                    self.reply(&key, json!({"confirmed": true}));
                    return vec![];
                }
                let body = self.approval(tool, input);
                let id = str(&call, "call");
                about = self.tools.contains_key(id).then(|| id.to_string());
                let tool = tool.into();
                (Dialog::Approval { grant, tool }, body)
            }
            "confirm" => (
                Dialog::Confirm,
                RequestBody::Approval {
                    title,
                    detail: Some(text).filter(|t| !t.is_empty()),
                    always: None,
                },
            ),
            "select" => {
                let options = message["options"].as_array().into_iter().flatten();
                let options = options.filter_map(Value::as_str).map(|label| Choice {
                    label: label.into(),
                    detail: None,
                });
                (Dialog::Select, question(options.collect(), false))
            }
            "input" | "editor" => (Dialog::Text, question(vec![], true)),
            "notify" => {
                let level = match str(message, "notifyType") {
                    "error" => NoticeLevel::Error,
                    "warning" => NoticeLevel::Warning,
                    _ => NoticeLevel::Info,
                };
                return vec![self.notice(level, text)];
            }
            "setStatus" if str(message, "statusKey") == GATE => {
                self.state.gate = message["statusText"].as_str().map(Into::into);
                return vec![];
            }
            // Decoration of pi's own terminal.
            _ => return vec![],
        };
        if let Some(ms) = message["timeout"].as_u64() {
            self.expiring.push((key.clone(), Duration::from_millis(ms)));
        }
        self.dialogs.insert(key.clone(), dialog);
        vec![Event::Request {
            key,
            agent: None,
            call: about,
            body,
        }]
    }
}

fn failed(message: String) -> TurnOutcome {
    TurnOutcome::Failed { message }
}

/// pi passes on each provider's own words.
fn is_limit(message: &str) -> bool {
    let message = message.to_lowercase();
    ["usage limit", "rate limit", "rate_limit", "quota", "429"]
        .iter()
        .any(|sign| message.contains(sign))
}

fn str<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn text_item(key: String, text: String, reasoning: bool, streaming: bool) -> Event {
    Event::Item {
        key,
        agent: None,
        body: if reasoning {
            ItemBody::Reasoning { text }
        } else {
            ItemBody::Text { text }
        },
        streaming,
    }
}

fn tool_item(key: String, call: ToolCall) -> Event {
    Event::Item {
        key,
        agent: None,
        streaming: call.status == ToolStatus::Running,
        body: ItemBody::Tool(call),
    }
}

fn content_text(content: &Value) -> String {
    let parts = content.as_array().into_iter().flatten();
    let texts = parts.map(|part| match str(part, "type") {
        "image" => "[image]",
        _ => str(part, "text"),
    });
    texts.collect::<Vec<_>>().join("\n")
}

/// Without terminal colours and other control sequences.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip a CSI sequence up to its final letter; drop a lone escape.
            if chars.as_str().starts_with('[') {
                chars.next();
                chars.find(|c| ('@'..='~').contains(c));
            }
        } else if !c.is_control() || matches!(c, '\n' | '\t') {
            out.push(c);
        }
    }
    out
}

/// By name, because pi's extensions add tools of any kind.
fn classify(name: &str) -> ToolClass {
    match name {
        "bash" | "powershell" => ToolClass::Command,
        "read" => ToolClass::Read,
        "edit" | "write" => ToolClass::Edit,
        "grep" | "find" | "ls" | "tool_search" => ToolClass::Search,
        "mcp" => ToolClass::Mcp,
        "Agent" | "subagent" | "task" => ToolClass::Agent,
        _ if name.starts_with("mcp__") => ToolClass::Mcp,
        _ if name.contains("web") || name.contains("fetch") => ToolClass::Web,
        _ => ToolClass::Other,
    }
}

fn title(name: &str, args: &Value, cwd: &Path) -> String {
    if let Some((server, tool)) = name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
        return format!("{server}: {tool}");
    }
    let first = |keys: &[&str]| {
        let mut found = keys.iter().filter_map(|key| args[*key].as_str());
        found.find(|text| !text.trim().is_empty())
    };
    let text = match first(&[
        "command",
        "pattern",
        "query",
        "url",
        "description",
        "prompt",
    ]) {
        Some(text) => text.into(),
        None => match first(&["path", "file_path"]) {
            Some(path) => match Path::new(path).strip_prefix(cwd) {
                Ok(inside) if inside.as_os_str().is_empty() => ".".into(),
                Ok(inside) => inside.display().to_string(),
                Err(_) => path.into(),
            },
            None => name.into(),
        },
    };
    one_line(&text, 200)
}
