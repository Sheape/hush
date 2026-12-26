use crate::{Event, TurnOutcome, prompt::one_line};
use hush_core::{
    transcript::{ItemBody, NoticeLevel, ToolCall, ToolClass, ToolStatus},
    usage::{Cost, CostBasis, Tokens},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Totals {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
    micro_usd: u64,
}

impl Totals {
    fn read(usage: &Value) -> Self {
        let count = |name: &str| usage[name].as_u64().unwrap_or(0);
        let usd = usage["cost_usd"].as_f64().unwrap_or(0.0);
        Self {
            input: count("input_tokens"),
            cached: count("cached_tokens"),
            cache_write: count("cache_write_tokens"),
            output: count("output_tokens"),
            micro_usd: Cost::from_usd(usd, CostBasis::Reported).micro_usd,
        }
    }

    fn since(self, earlier: Self) -> Self {
        Self {
            input: self.input.saturating_sub(earlier.input),
            cached: self.cached.saturating_sub(earlier.cached),
            cache_write: self.cache_write.saturating_sub(earlier.cache_write),
            output: self.output.saturating_sub(earlier.output),
            micro_usd: self.micro_usd.saturating_sub(earlier.micro_usd),
        }
    }

    fn tokens(self) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(self.cached + self.cache_write),
            cache_read: self.cached,
            cache_write: self.cache_write,
            output: self.output,
            reasoning: 0,
        }
    }
}

const UNTRUSTED: &str = "This folder is not trusted";

pub(super) struct Exit {
    pub code: Option<i32>,
    pub stderr: String,
    pub stopped: bool,
}

struct Stream {
    key: String,
    reasoning: bool,
    text: String,
    open: bool,
}

impl Stream {
    fn item(&self) -> Event {
        let text = self.text.clone();
        Event::Item {
            key: self.key.clone(),
            agent: None,
            body: match self.reasoning {
                true => ItemBody::Reasoning { text },
                false => ItemBody::Text { text },
            },
            streaming: self.open,
        }
    }
}

pub(super) struct Decoder {
    turn: u64,
    model: Option<String>,
    on_plan: Option<bool>,
    pub session: Option<String>,
    pub delivered: bool,
    pub totals: Option<Totals>,
    outcome: Option<TurnOutcome>,
    items: u32,
    streams: Vec<Stream>,
    tool: Option<ToolCall>,
    retry: Option<String>,
}

impl Decoder {
    pub fn new(
        turn: u64,
        model: Option<String>,
        earlier: Option<Totals>,
        on_plan: Option<bool>,
    ) -> Self {
        Self {
            turn,
            model,
            on_plan,
            session: None,
            delivered: false,
            totals: earlier,
            outcome: None,
            items: 0,
            streams: vec![],
            tool: None,
            retry: None,
        }
    }

    pub fn finished(&self) -> bool {
        self.outcome.is_some()
    }

    pub fn decode(&mut self, line: &Value) -> Vec<Event> {
        let text = |name: &str| line[name].as_str().unwrap_or_default();
        let mut out = vec![];
        match text("type") {
            "session" => {
                if line["resumed"] == false {
                    self.totals = Some(Totals::default());
                }
                self.session = line["id"].as_str().map(Into::into);
                out.push(Event::Ready {
                    session: self.session.clone(),
                    model: self.model.clone(),
                });
            }
            "model_call" => {
                self.delivered = true;
                self.close_streams(&mut out);
                self.streams.retain(|s| s.text.is_empty());
            }
            kind @ ("text" | "reasoning") => {
                self.retry = None;
                self.append(kind == "reasoning", text("delta"), &mut out);
            }
            "tool_start" => {
                self.retry = None;
                self.close_streams(&mut out);
                self.streams.clear();
                self.close_tool(ToolStatus::Cancelled, &mut out);
                let call = tool_call(self.key(), text("name"), &line["args"]);
                out.push(tool_item(&call));
                self.tool = Some(call);
            }
            "tool_end" => {
                if let Some(mut call) = self.tool.take() {
                    let bash = text("name") == "bash";
                    (call.output, call.exit_code, call.status) = tool_result(bash, text("result"));
                    out.push(tool_item(&call));
                }
            }
            "retry" => self.retry(line, &mut out),
            "compaction" => {
                let count = |name: &str| line[name].as_u64().unwrap_or(0);
                let text = format!(
                    "Freehand summarised the conversation: {} tokens became about {}.",
                    count("tokens_before"),
                    count("estimated_tokens_after"),
                );
                let key = self.key();
                out.push(notice(key, NoticeLevel::Info, text));
            }
            "compaction_failed" => {
                let text = format!("Freehand could not summarise: {}", text("error"));
                let key = self.key();
                out.push(notice(key, NoticeLevel::Warning, text));
            }
            "result" => self.result(line, &mut out),
            other => tracing::debug!(kind = other, "skipped a Freehand event"),
        }
        out
    }

    pub fn end(&mut self, exit: Exit) -> Vec<Event> {
        let mut out = vec![];
        self.close_streams(&mut out);
        self.close_tool(ToolStatus::Cancelled, &mut out);
        if let Some(line) = exit.stderr.lines().find(|l| l.starts_with(UNTRUSTED)) {
            out.push(notice(
                "folder-not-trusted".into(),
                NoticeLevel::Info,
                line.into(),
            ));
        }
        let outcome = match self.outcome.take() {
            _ if exit.stopped => TurnOutcome::Interrupted,
            Some(outcome) => outcome,
            None if exit.code == Some(130) => TurnOutcome::Interrupted,
            None => TurnOutcome::Failed {
                message: crash_message(&exit),
            },
        };
        out.push(Event::TurnEnded(outcome));
        out
    }

    fn key(&mut self) -> String {
        self.items += 1;
        format!("turn{}/{}", self.turn, self.items)
    }

    fn append(&mut self, reasoning: bool, delta: &str, out: &mut Vec<Event>) {
        if let Some(stream) = self.streams.iter_mut().find(|s| s.open) {
            if stream.reasoning == reasoning {
                stream.text.push_str(delta);
                out.push(Event::Delta {
                    key: stream.key.clone(),
                    text: delta.into(),
                });
                return;
            }
            self.close_streams(out);
        }
        let dropped = |s: &Stream| s.reasoning == reasoning && s.text.is_empty();
        let at = match self.streams.iter().position(dropped) {
            Some(at) => at,
            None => {
                let key = self.key();
                self.streams.push(Stream {
                    key,
                    reasoning,
                    text: String::new(),
                    open: true,
                });
                self.streams.len() - 1
            }
        };
        let stream = &mut self.streams[at];
        stream.text = delta.into();
        stream.open = true;
        out.push(stream.item());
    }

    fn close_streams(&mut self, out: &mut Vec<Event>) {
        for stream in self.streams.iter_mut().filter(|s| s.open) {
            stream.open = false;
            out.push(stream.item());
        }
    }

    fn close_tool(&mut self, status: ToolStatus, out: &mut Vec<Event>) {
        if let Some(mut call) = self.tool.take() {
            call.status = status;
            out.push(tool_item(&call));
        }
    }

    fn retry(&mut self, line: &Value, out: &mut Vec<Event>) {
        for stream in self.streams.iter_mut().filter(|s| !s.text.is_empty()) {
            stream.text.clear();
            stream.open = false;
            out.push(stream.item());
        }
        let text = if line["waiting_for_network"] == true {
            "No connection. Freehand keeps trying until you stop the turn.".into()
        } else {
            let of = match line["max_retries"].as_u64() {
                Some(max) => format!(" of {max}"),
                None => String::new(),
            };
            format!(
                "The model request failed ({}). Trying again in {:.0} s, attempt {}{of}.",
                line["reason"].as_str().unwrap_or("no reason given"),
                line["wait_s"].as_f64().unwrap_or(0.0),
                line["attempt"].as_u64().unwrap_or(1),
            )
        };
        let key = self.retry.take().unwrap_or_else(|| self.key());
        self.retry = Some(key.clone());
        out.push(notice(key, NoticeLevel::Warning, text));
    }

    fn result(&mut self, line: &Value, out: &mut Vec<Event>) {
        self.close_streams(out);
        self.usage(line, out);
        let status = line["status"].as_str().unwrap_or("unknown");
        let message = match line["summary"].as_str().unwrap_or_default().trim() {
            "" => format!("Freehand stopped: {}", status.replace('_', " ")),
            summary => summary.to_string(),
        };
        self.outcome = Some(match status {
            "done" | "replied" => TurnOutcome::Completed,
            "stopped_usage_limit" => TurnOutcome::LimitReached { message },
            _ => TurnOutcome::Failed { message },
        });
    }

    fn usage(&mut self, line: &Value, out: &mut Vec<Event>) {
        if !line["usage"].is_object() {
            return;
        }
        let now = Totals::read(&line["usage"]);
        let Some(earlier) = self.totals.replace(now) else {
            let key = self.key();
            let text = "This session began outside hush and Freehand reports only its total, so \
                        the tokens of this turn are not counted.";
            out.push(notice(key, NoticeLevel::Info, text.into()));
            return;
        };
        let used = now.since(earlier);
        if used.tokens().total() == 0 {
            return;
        }
        let model = line["model"].as_str().map(Into::into);
        let model = model.or_else(|| self.model.clone());
        let model = model.unwrap_or_else(|| "unknown".into());
        out.push(Event::Usage {
            key: format!("turn{}/{model}", self.turn),
            agent: None,
            model,
            tokens: used.tokens(),
            cost: (used.micro_usd > 0).then_some(Cost {
                micro_usd: used.micro_usd,
                basis: CostBasis::Reported,
            }),
            on_plan: self.on_plan,
        });
    }
}

pub(super) fn notice(key: String, level: NoticeLevel, text: String) -> Event {
    Event::Item {
        key,
        agent: None,
        body: ItemBody::Notice { level, text },
        streaming: false,
    }
}

fn tool_item(call: &ToolCall) -> Event {
    Event::Item {
        key: call.call_id.clone(),
        agent: None,
        body: ItemBody::Tool(call.clone()),
        streaming: false,
    }
}

fn tool_call(call_id: String, name: &str, args: &Value) -> ToolCall {
    const TITLE: usize = 200;
    let command = args["command"].as_str().filter(|_| name == "bash");
    let (name, class, title, input) = match (command, command.and_then(mcp_call)) {
        (_, Some(call)) => {
            let title = match call.arguments.as_object() {
                Some(a) if !a.is_empty() => {
                    format!("{}: {} {}", call.server, call.tool, call.arguments)
                }
                _ => format!("{}: {}", call.server, call.tool),
            };
            let input = json!({
                "server": call.server, "tool": call.tool, "arguments": call.arguments,
            });
            (call.tool, ToolClass::Mcp, title, input)
        }
        (Some(command), None) => (
            name.into(),
            ToolClass::Command,
            command.into(),
            args.clone(),
        ),
        (None, None) => (name.into(), ToolClass::Other, name.into(), args.clone()),
    };
    ToolCall {
        call_id,
        name,
        class,
        title: one_line(&title, TITLE),
        input,
        output: String::new(),
        diff: None,
        status: ToolStatus::Running,
        exit_code: None,
    }
}

fn tool_result(bash: bool, result: &str) -> (String, Option<i32>, ToolStatus) {
    let (output, last) = result.rsplit_once('\n').unwrap_or(("", result));
    let code = last
        .strip_prefix("[exit ")
        .and_then(|rest| rest.split_once(','))
        .and_then(|(code, _)| code.parse().ok());
    match code {
        Some(0) => (output.into(), code, ToolStatus::Ok),
        Some(_) => (output.into(), code, ToolStatus::Failed),
        None if result.starts_with("bash: blocked by hook") => {
            (result.into(), None, ToolStatus::Declined)
        }
        None if bash => (result.into(), None, ToolStatus::Failed),
        None => (result.into(), None, ToolStatus::Ok),
    }
}

fn crash_message(exit: &Exit) -> String {
    let lines = exit.stderr.lines().filter(|l| !l.starts_with(UNTRUSTED));
    let mut message = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    if message.contains("Traceback (most recent call last)") {
        let last = message.lines().last().unwrap_or_default();
        message = match last.split_once(": ") {
            Some((class, text)) if !class.contains(' ') => text.into(),
            _ => last.into(),
        };
    }
    match (message.is_empty(), exit.code) {
        (false, _) => message,
        (true, Some(code)) => format!("Freehand ended with exit code {code} and no result."),
        (true, None) => "Freehand was killed before it finished.".into(),
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct McpCall {
    pub server: String,
    pub tool: String,
    pub arguments: Value,
}

pub(super) fn mcp_call(command: &str) -> Option<McpCall> {
    let (command, stdin) = split_heredoc(command.trim())?;
    let words = simple_command(command)?;
    let mut words = words
        .iter()
        .map(String::as_str)
        .skip_while(|w| w.starts_with("FREEHAND_HOME="));
    let program = words.next()?;
    if program.rsplit('/').next() != Some("freehand") || words.next() != Some("mcp") {
        return None;
    }
    let action = words.next()?;
    let mut rest = vec![];
    while let Some(word) = words.next() {
        match word {
            "--timeout" => _ = words.next()?,
            w if w == "--json" || w.starts_with("--timeout=") => {}
            w => rest.push(w),
        }
    }
    let (server, tool, arguments) = match (action, rest.as_slice()) {
        ("tools", [server]) => (server, "list tools".into(), json!({})),
        ("tools", [server, tool]) => (server, format!("describe {tool}"), json!({})),
        ("call", [server, tool]) => (server, tool.to_string(), json!({})),
        ("call", [server, tool, arguments]) => {
            let text = match (*arguments, stdin) {
                ("-", Some(stdin)) => stdin,
                (text, _) => text,
            };
            let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
            (server, tool.to_string(), value)
        }
        _ => return None,
    };
    Some(McpCall {
        server: server.to_string(),
        tool,
        arguments,
    })
}

fn split_heredoc(command: &str) -> Option<(&str, Option<&str>)> {
    let Some((head, body)) = command.split_once('\n') else {
        return Some((command, None));
    };
    let Some((head, mark)) = head.split_once("<<") else {
        return Some((command, None));
    };
    let end = mark.trim().trim_matches(['\'', '"']);
    if end.is_empty() || !end.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    if end == mark.trim() && body.contains(['$', '`']) {
        return None;
    }
    let (input, after) = match body.strip_prefix(end) {
        Some(after) => ("", after),
        None => body.split_once(&format!("\n{end}"))?,
    };
    after.is_empty().then_some((head, Some(input)))
}

fn simple_command(command: &str) -> Option<Vec<String>> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => words.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next()?),
            ';' | '&' | '|' | '<' | '>' | '(' | ')' | '$' | '`' | '\n' => return None,
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Some(words)
}
