//! Turns the output of `agy --output-format stream-json` into events.

use super::{
    gate::Ask,
    tools::{Names, is_edit},
};
use crate::{Event, TurnOutcome, prompt::one_line};
use hush_core::{
    agent::AgentStatus,
    harness::Effort,
    request::RequestBody,
    transcript::{ItemBody, NoticeLevel, ToolCall, ToolClass, ToolStatus},
    usage::{ContextUse, Tokens},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Counters since the conversation began, over all processes that continued it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub turns: u64,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Totals {
    fn read(result: &Value) -> Self {
        let tokens = tokens(&result["usage"]);
        Self {
            turns: result["num_turns"].as_u64().unwrap_or(0),
            input: tokens.input,
            cache_read: tokens.cache_read,
            output: tokens.output,
            reasoning: tokens.reasoning,
        }
    }

    /// The one turn between `earlier` and now. `None` if there was not exactly one,
    /// as when the user continued the conversation in a terminal.
    fn turn_since(self, earlier: Self) -> Option<Tokens> {
        (self.turns == earlier.turns + 1).then_some(())?;
        Some(Tokens {
            input: self.input.checked_sub(earlier.input)?,
            cache_read: self.cache_read.checked_sub(earlier.cache_read)?,
            cache_write: 0,
            output: self.output.checked_sub(earlier.output)?,
            reasoning: self.reasoning.checked_sub(earlier.reasoning)?,
        })
    }
}

/// `input_tokens` leaves cached tokens out, and `output_tokens` includes thinking.
fn tokens(usage: &Value) -> Tokens {
    let count = |name: &str| usage[name].as_u64().unwrap_or(0);
    Tokens {
        input: count("input_tokens"),
        cache_read: count("cache_read_tokens"),
        cache_write: 0,
        output: count("output_tokens"),
        reasoning: count("thinking_tokens"),
    }
}

/// Split a slug such as `gemini-4-hydrogen-low` into model and effort.
pub fn split_model(slug: &str) -> (&str, Option<Effort>) {
    const EFFORTS: [(&str, Effort); 6] = [
        ("-none", Effort::None),
        ("-low", Effort::Low),
        ("-medium", Effort::Medium),
        ("-high", Effort::High),
        ("-xhigh", Effort::XHigh),
        ("-max", Effort::Max),
    ];
    EFFORTS
        .iter()
        .find_map(|(end, effort)| Some((slug.strip_suffix(end)?, Some(*effort))))
        .unwrap_or((slug, None))
}

#[derive(Default)]
struct Turn {
    /// `<conversation>/<first step>`. Step numbers never repeat in a conversation, so
    /// this stays unique when another process continues it.
    key: Option<String>,
    text: Option<(String, String)>,
    /// Running calls, and the last one to finish.
    tools: Vec<(String, ToolCall)>,
    used: Tokens,
    /// Subagents asked for that have not started: role and task.
    launching: Vec<(Option<String>, Option<String>)>,
    interrupted: bool,
}

pub struct Decoder {
    names: Names,
    model: Option<String>,
    pub conversation: Option<String>,
    /// As of the last finished turn. `None` for a conversation that began elsewhere.
    pub totals: Option<Totals>,
    turn: Option<Turn>,
    subagents: BTreeMap<String, AgentStatus>,
    requests: BTreeMap<String, Option<String>>,
    /// By step, from the hook, which sees more of an edit than the stream does.
    diffs: HashMap<u64, String>,
    /// Why the process is about to exit, said outside a turn.
    pub complaint: Option<String>,
}

impl Decoder {
    /// `earlier` is what `resume` had used so far, if known.
    pub fn new(
        names: Names,
        model: Option<String>,
        resume: Option<String>,
        earlier: Option<Totals>,
    ) -> Self {
        Self {
            names,
            model: model.map(|m| split_model(&m).0.to_string()),
            conversation: resume,
            totals: earlier,
            turn: None,
            subagents: BTreeMap::new(),
            requests: BTreeMap::new(),
            diffs: HashMap::new(),
            complaint: None,
        }
    }

    pub fn in_turn(&self) -> bool {
        self.turn.is_some()
    }

    pub fn is_open(&self, request: &str) -> bool {
        self.requests.contains_key(request)
    }

    pub fn set_model(&mut self, model: Option<&str>) {
        self.model = model.map(|m| split_model(m).0.to_string());
    }

    /// A prompt is on its way, or the harness began to work by itself.
    pub fn begin(&mut self) -> Vec<Event> {
        if self.turn.is_some() {
            return vec![];
        }
        self.turn = Some(Turn::default());
        vec![Event::TurnStarted]
    }

    /// Whatever ends the running turn now, it was hush that stopped it.
    pub fn interrupt(&mut self) {
        if let Some(turn) = &mut self.turn {
            turn.interrupted = true;
        }
    }

    pub fn decode(&mut self, line: &Value) -> Vec<Event> {
        match line["event"].as_str() {
            Some("init") => self.init(line),
            Some("step_update") => self.step(&line["step_update"]),
            Some("result") => self.result(&line["result"]),
            other => {
                tracing::debug!(?other, "skipped an Antigravity event");
                vec![]
            }
        }
    }

    fn init(&mut self, line: &Value) -> Vec<Event> {
        let id = line["conversation_id"].as_str().map(String::from);
        if id != self.conversation {
            self.conversation = id;
            self.totals = Some(Totals::default());
        }
        if let Some(model) = line["init"]["model"].as_str() {
            self.set_model(Some(model));
        }
        vec![Event::Ready {
            session: self.conversation.clone(),
            model: self.model.clone(),
        }]
    }

    fn step(&mut self, step: &Value) -> Vec<Event> {
        let conversation = step["conversation_id"].as_str().unwrap_or_default();
        if self
            .conversation
            .as_deref()
            .is_some_and(|c| c != conversation)
        {
            tracing::debug!("skipped a step of another conversation");
            return vec![];
        }
        let kind = step["step_type"].as_str().unwrap_or_default();
        let works = matches!(kind, "user_input" | "agent_response" | "tool" | "subagent");
        let mut out = match works {
            true => self.begin(),
            false => vec![],
        };
        let Some(turn) = &mut self.turn else {
            return out;
        };
        let index = step["step_index"].as_u64().unwrap_or(0);
        let key = format!("{conversation}/{index}");
        turn.key.get_or_insert_with(|| key.clone());
        let state = step["state"].as_str().unwrap_or_default();
        match kind {
            "agent_response" => text(turn, &key, state, step, &mut out),
            "tool" => self.tool(&key, index, state, step, &mut out),
            "subagent" => self.launch(&key, state, step, &mut out),
            _ => {}
        }
        if step["usage"].is_object() {
            self.count(&step["usage"], kind == "agent_response", &mut out);
        }
        out
    }

    /// Add up the steps, so that a long turn shows what it uses while it runs.
    fn count(&mut self, usage: &Value, is_answer: bool, out: &mut Vec<Event>) {
        let step = tokens(usage);
        let Some(turn) = &mut self.turn else { return };
        turn.used = turn.used + step;
        let used = turn.used;
        if is_answer {
            out.push(Event::Context {
                agent: None,
                context: ContextUse {
                    used: step.total(),
                    window: None,
                },
            });
        }
        out.extend(self.usage(used));
    }

    fn usage(&self, tokens: Tokens) -> Option<Event> {
        let key = self.turn.as_ref()?.key.clone()?;
        (tokens.total() > 0).then(|| Event::Usage {
            key,
            agent: None,
            model: self.model.clone().unwrap_or_else(|| "unknown".into()),
            tokens,
            cost: None,
            on_plan: None,
        })
    }

    fn tool(&mut self, key: &str, index: u64, state: &str, step: &Value, out: &mut Vec<Event>) {
        let Some(turn) = &mut self.turn else { return };
        let info = &step["tool_info"];
        let name = info["name"].as_str().or(step["tool_name"].as_str());
        let name = name.unwrap_or("tool");
        let args = &info["parameters"];
        let (class, title) = self.names.describe(name, args);
        let mcp = self.names.mcp(name, args);
        let mut call = ToolCall {
            call_id: key.into(),
            name: mcp.map_or_else(|| name.to_string(), |(_, tool)| tool),
            class,
            title,
            input: match name {
                "call_mcp_tool" => args["Arguments"].clone(),
                _ => args.clone(),
            },
            output: info["output"].as_str().unwrap_or_default().into(),
            diff: self.diffs.get(&index).cloned(),
            status: ToolStatus::Running,
            exit_code: None,
        };
        call.status = match state {
            "DONE" => ToolStatus::Ok,
            "ERROR" | "INVALID" => ToolStatus::Failed,
            "CANCELED" | "INTERRUPTED" => ToolStatus::Cancelled,
            _ => ToolStatus::Running,
        };
        if let Some(message) = info["error"]["message"].as_str() {
            call.output = message.into();
            let declined = ["denied by pre-tool hook", "user denied permission"];
            if declined.iter().any(|d| message.contains(d)) {
                call.status = ToolStatus::Declined;
            }
        }
        if class == ToolClass::Command {
            command_output(&mut call);
        }
        turn.tools
            .retain(|(k, c)| k != key && c.status == ToolStatus::Running);
        turn.tools.push((key.into(), call.clone()));
        out.push(tool_item(key, call));
    }

    /// `DONE` means the subagents are at work, not that they are finished.
    fn launch(&mut self, key: &str, state: &str, step: &Value, out: &mut Vec<Event>) {
        let Some(turn) = &mut self.turn else { return };
        let list = step["subagent_info"]["subagents"].as_array();
        let list = list.map(Vec::as_slice).unwrap_or_default();
        let field = |s: &Value, name: &str| {
            let text = s[name].as_str().filter(|t| !t.is_empty());
            text.map(|t| one_line(t, 200))
        };
        let about = |s: &Value| {
            let name = field(s, "role").or_else(|| field(s, "type_name"));
            (name, field(s, "initial_prompt"))
        };
        match state {
            "ACTIVE" => turn.launching = list.iter().map(about).collect(),
            "DONE" => {
                turn.launching.clear();
                for s in list {
                    let Some(id) = s["conversation_id"].as_str() else {
                        continue;
                    };
                    let (name, task) = about(s);
                    let status = self.subagents.entry(id.into());
                    let status = *status.or_insert(AgentStatus::Working);
                    out.push(subagent(id, name, task, status));
                }
            }
            "ERROR" => {
                turn.launching.clear();
                let error = step["error"]["message"].as_str();
                let error = error.or(step["tool_info"]["error"]["message"].as_str());
                let title = list.first().and_then(|s| about(s).0);
                let call = ToolCall {
                    call_id: key.into(),
                    name: "invoke_subagent".into(),
                    class: ToolClass::Agent,
                    title: title.unwrap_or_else(|| "Start a subagent".into()),
                    input: step["subagent_info"].clone(),
                    output: error.unwrap_or_default().into(),
                    diff: None,
                    status: ToolStatus::Failed,
                    exit_code: None,
                };
                out.push(tool_item(key, call));
            }
            _ => {}
        }
    }

    /// The hook reports a call that is about to run. It is the only sign of life from
    /// a subagent, whose steps never reach the stream.
    pub fn hook(&mut self, ask: &Ask, diff: Option<String>) -> Vec<Event> {
        let mut out = self.begin();
        let Some(id) = ask.subagent() else {
            if let Some(diff) = diff {
                self.diffs.insert(ask.step_idx, diff);
            }
            return out;
        };
        let call = &ask.tool_call;
        let reports = call.name == "send_message"
            && call.args["Recipient"].as_str() == Some(&ask.root_conversation_id);
        let status = match reports {
            true => AgentStatus::Done,
            false => AgentStatus::Working,
        };
        let launching = self.turn.as_mut().map(|t| &mut t.launching);
        let (name, task) = match (self.subagents.get(id), launching) {
            (Some(known), _) if *known == status => return out,
            // The hook overtook the step that ties this id to a role.
            (None, Some(launching)) if launching.len() == 1 => launching.remove(0),
            _ => (None, None),
        };
        self.subagents.insert(id.into(), status);
        out.push(subagent(id, name, task, status));
        out
    }

    pub fn request(&mut self, ask: &Ask, body: RequestBody) -> Event {
        let agent = ask.subagent().map(String::from);
        // The hook can overtake the step.
        let step = format!("{}/{}", ask.conversation_id, ask.step_idx);
        let mut tools = self.turn.iter().flat_map(|turn| &turn.tools);
        let is_approval = matches!(body, RequestBody::Approval { .. });
        let call = (is_approval && tools.any(|(key, _)| *key == step)).then_some(step);
        self.requests.insert(ask.key(), agent.clone());
        Event::Request {
            key: ask.key(),
            agent,
            call,
            body,
        }
    }

    pub fn close_request(&mut self, key: &str) -> Option<Event> {
        self.requests.remove(key)?;
        Some(Event::RequestClosed { key: key.into() })
    }

    fn result(&mut self, result: &Value) -> Vec<Event> {
        let now = Totals::read(result);
        let error = result["error"].as_str().unwrap_or_default();
        let failed = result["status"].as_str() != Some("SUCCESS");
        let Some(turn) = &mut self.turn else {
            if failed {
                self.complaint = Some(explain(error));
            }
            return vec![];
        };
        let mut out = vec![];
        // A turn that never began is not counted and reports zeros.
        if now.turns > 0 {
            let exact = self.totals.and_then(|earlier| now.turn_since(earlier));
            let used = exact.unwrap_or(turn.used);
            self.totals = Some(now);
            out.extend(self.usage(used));
        }
        out.extend(self.denied(&result["denied_actions"]));
        let outcome = match (failed, result["finished_reason"].as_str()) {
            (_, Some("interrupted")) => TurnOutcome::Interrupted,
            (false, _) => TurnOutcome::Completed,
            (true, _) if is_limit(error) => TurnOutcome::LimitReached {
                message: explain(error),
            },
            _ => TurnOutcome::Failed {
                message: explain(error),
            },
        };
        out.extend(self.end(outcome));
        out
    }

    /// `agy` ends a turn at the first call it denies itself, and calls that a success.
    fn denied(&mut self, actions: &Value) -> Vec<Event> {
        let actions = actions.as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(turn) = self.turn.as_mut().filter(|_| !actions.is_empty()) else {
            return vec![];
        };
        let mut out = vec![];
        // The step may even be reported as done, though without output.
        if let Some((key, call)) = turn.tools.last_mut()
            && call.status == ToolStatus::Ok
            && call.output.is_empty()
        {
            call.status = ToolStatus::Declined;
            out.push(tool_item(key, call.clone()));
        }
        let name = |a: &Value| {
            let name = a["display_name"].as_str().or(a["action"].as_str());
            name.map(String::from)
        };
        let names: Vec<String> = actions.iter().filter_map(name).collect();
        let text = format!(
            "Antigravity refused to use {} and ended the turn there. Either a permission rule in \
             its settings forbids it, or hush could not be asked. The work may be incomplete.",
            names.join(", ")
        );
        let key = format!("{}/denied", turn.key.as_deref().unwrap_or_default());
        out.push(notice(key, NoticeLevel::Warning, text));
        out
    }

    /// End the running turn, if any, and everything it left open. A turn's result
    /// waits for its subagents, so they end with it.
    pub fn end(&mut self, outcome: TurnOutcome) -> Vec<Event> {
        let Some(turn) = self.turn.take() else {
            return vec![];
        };
        let outcome = match turn.interrupted {
            true => TurnOutcome::Interrupted,
            false => outcome,
        };
        let mut out = vec![];
        if let Some((key, text)) = turn.text {
            out.push(text_item(&key, text, false));
        }
        for (key, mut call) in turn.tools {
            if call.status == ToolStatus::Running {
                call.status = ToolStatus::Cancelled;
                out.push(tool_item(&key, call));
            }
        }
        for key in std::mem::take(&mut self.requests).into_keys() {
            out.push(Event::RequestClosed { key });
        }
        let last = match outcome {
            TurnOutcome::Completed => AgentStatus::Done,
            _ => AgentStatus::Stopped,
        };
        for (id, status) in self.subagents.iter_mut().filter(|(_, s)| s.is_active()) {
            *status = last;
            out.push(subagent(id, None, None, last));
        }
        self.diffs.clear();
        out.push(Event::TurnEnded(outcome));
        out
    }
}

fn text(turn: &mut Turn, key: &str, state: &str, step: &Value, out: &mut Vec<Event>) {
    let delta = step["text_delta"].as_str().unwrap_or_default();
    let done = state != "ACTIVE";
    // Two answers never overlap, but should one be left open, close it.
    if let Some((old, text)) = turn.text.take_if(|(open, _)| open != key) {
        out.push(text_item(&old, text, false));
    }
    match (&mut turn.text, done) {
        (Some((_, text)), true) => {
            text.push_str(delta);
            out.push(text_item(key, text.trim_end().into(), false));
            turn.text = None;
        }
        (Some((_, text)), false) => {
            text.push_str(delta);
            if !delta.is_empty() {
                out.push(Event::Delta {
                    key: key.into(),
                    text: delta.into(),
                });
            }
        }
        // A model call that only asked for tools.
        (None, _) if delta.trim().is_empty() => {}
        (None, true) => out.push(text_item(key, delta.trim_end().into(), false)),
        (None, false) => {
            turn.text = Some((key.into(), delta.into()));
            out.push(text_item(key, delta.into(), true));
        }
    }
}

/// `Command exited with code 1.\n\nCommand output:\n…`. A failed command is still a
/// step that is `DONE`.
fn command_output(call: &mut ToolCall) {
    if let Some(rest) = call.output.strip_prefix("Command exited with code ")
        && let Some((code, rest)) = rest.split_once('.')
        && let Ok(code) = code.parse::<i32>()
    {
        call.exit_code = Some(code);
        if code != 0 && call.status == ToolStatus::Ok {
            call.status = ToolStatus::Failed;
        }
        let rest = rest.trim_start_matches('\n');
        call.output = rest
            .strip_prefix("Command output:\n")
            .unwrap_or(rest)
            .into();
    }
    if call.output.contains("\r\n") {
        call.output = call.output.replace("\r\n", "\n");
    }
}

fn is_limit(error: &str) -> bool {
    let error = error.to_lowercase();
    ["quota", "rate limit", "resource_exhausted", "usage limit"]
        .iter()
        .any(|sign| error.contains(sign))
}

/// The error in words the user can act on.
pub fn explain(error: &str) -> String {
    let first = error.lines().next().unwrap_or_default().trim();
    if first.contains("authentication failed") || first.contains("authentication required") {
        return "Antigravity is signed out; run `agy login` in a terminal.".into();
    }
    match first {
        "" => "Antigravity gave no reason".into(),
        first => one_line(first, 500),
    }
}

pub fn notice(key: String, level: NoticeLevel, text: String) -> Event {
    Event::Item {
        key,
        agent: None,
        body: ItemBody::Notice { level, text },
        streaming: false,
    }
}

fn text_item(key: &str, text: String, streaming: bool) -> Event {
    Event::Item {
        key: key.into(),
        agent: None,
        body: ItemBody::Text { text },
        streaming,
    }
}

fn tool_item(key: &str, mut call: ToolCall) -> Event {
    if is_edit(&call.name) && call.status == ToolStatus::Failed {
        // It did not happen.
        call.diff = None;
    }
    Event::Item {
        key: key.into(),
        agent: None,
        body: ItemBody::Tool(call),
        streaming: false,
    }
}

fn subagent(id: &str, name: Option<String>, task: Option<String>, status: AgentStatus) -> Event {
    Event::Subagent {
        key: id.into(),
        parent: None,
        name,
        task,
        model: None,
        status,
    }
}
