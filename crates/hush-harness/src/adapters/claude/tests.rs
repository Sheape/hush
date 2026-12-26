use super::*;
use crate::{TurnOutcome, approval::tests::*, testing::*};
use hush_core::{
    agent::AgentStatus,
    request::{Answer, RequestBody},
    transcript::{ToolCall, ToolClass, ToolStatus},
    usage::Tokens,
};
use proptest::prelude::*;
use std::collections::BTreeMap;

fn launch() -> Launch {
    Launch {
        program: "claude".into(),
        cwd: "/Users/dev/code/demo".into(),
        spec: AgentSpec {
            harness: HarnessKind::ClaudeCode,
            model: None,
            effort: None,
            permission: Permission::Ask,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: std::env::temp_dir(),
        helper: PathBuf::new(),
    }
}

fn hush_server() -> McpServer {
    McpServer {
        name: "hush".into(),
        command: "/bin/hush".into(),
        args: vec!["mcp".into()],
        env: vec![("TOKEN".into(), "secret".into())],
        trusted: true,
    }
}

fn is_message(line: &Value, uuid: &Value) -> bool {
    let uuids = line["user_message_uuids"].as_array();
    line["command_uuid"] == *uuid || uuids.is_some_and(|u| u.contains(uuid))
}

/// Replay a recording the way the session would have seen it: each prompt is sent
/// just before the harness first mentions it.
fn replay_with(name: &str, decoder: Decoder) -> Vec<Event> {
    replay_lines(name, fixture(&format!("claude/{name}.ndjson")), decoder)
}

fn replay_lines(name: &str, lines: Vec<Value>, mut decoder: Decoder) -> Vec<Event> {
    let mut prompts: Vec<Value> = fixture(&format!("claude/{name}.stdin.ndjson"))
        .into_iter()
        .filter(|m| m["type"] == "user")
        .map(|m| m["uuid"].clone())
        .collect();
    let mut events = vec![Event::Process { pid: 1 }];
    for mut line in lines {
        while prompts.first().is_some_and(|p| is_message(&line, p)) {
            let uuid = prompts.remove(0);
            events.extend(decoder.sent(uuid.as_str().unwrap()));
        }
        // The recordings used other request ids.
        let kind = &line["response"];
        if line["type"] != "control_response" {
        } else if kind["response"]["commands"].is_array() {
            line["response"]["request_id"] = INITIALIZE.into();
        } else if kind["response"]["still_queued"].is_array() {
            line["response"]["request_id"] = INTERRUPT.into();
        } else if kind["error"].is_string() {
            line["response"]["request_id"] = format!("{SETTING}-{}", events.len()).into();
        }
        events.extend(decoder.decode(&line));
    }
    events.extend(decoder.finish(None));
    check_contract(&events);
    events
}

fn replay(name: &str) -> Vec<Event> {
    replay_with(name, Decoder::new(&launch()))
}

fn tools(events: &[Event]) -> Vec<ToolCall> {
    let mut calls: Vec<ToolCall> = vec![];
    for event in events {
        if let Event::Item {
            body: ItemBody::Tool(call),
            ..
        } = event
        {
            match calls.iter_mut().find(|c| c.call_id == call.call_id) {
                Some(slot) => *slot = call.clone(),
                None => calls.push(call.clone()),
            }
        }
    }
    calls
}

fn rows(events: &[Event]) -> Vec<(ToolClass, String, ToolStatus)> {
    let row = |c: ToolCall| (c.class, c.title, c.status);
    tools(events).into_iter().map(row).collect()
}

fn outcomes(events: &[Event]) -> Vec<&TurnOutcome> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TurnEnded(outcome) => Some(outcome),
            _ => None,
        })
        .collect()
}

/// Usage as the store would hold it: by key, the last record wins.
fn usage(events: &[Event]) -> BTreeMap<String, (Option<String>, Tokens, u64)> {
    let mut out = BTreeMap::new();
    for event in events {
        if let Event::Usage {
            key,
            agent,
            tokens,
            cost,
            ..
        } = event
        {
            let cost = cost.map_or(0, |c| c.micro_usd);
            out.insert(key.clone(), (agent.clone(), *tokens, cost));
        }
    }
    out
}

/// What the recording itself says the session used, by its last running total.
fn reported(name: &str) -> (Tokens, u64) {
    let lines = fixture(&format!("claude/{name}.ndjson"));
    let last = lines.iter().rfind(|l| l["type"] == "result").unwrap();
    let mut sum = Tokens::default();
    let mut usd = 0.0;
    for m in last["modelUsage"].as_object().unwrap().values() {
        let n = |k: &str| m[k].as_u64().unwrap();
        sum = sum
            + Tokens {
                input: n("inputTokens"),
                cache_read: n("cacheReadInputTokens"),
                cache_write: n("cacheCreationInputTokens"),
                output: n("outputTokens"),
                reasoning: n("thinkingTokens"),
            };
        usd += m["costUSD"].as_f64().unwrap();
    }
    (sum, (usd * 1e6).round() as u64)
}

const COMPLETED: TurnOutcome = TurnOutcome::Completed;
const INTERRUPTED: TurnOutcome = TurnOutcome::Interrupted;

#[test]
fn every_recording_keeps_the_contract_and_adds_up() {
    for name in recordings() {
        let events = replay(&name);
        // These two begin with the total of the session they continue.
        if ["resume_turn", "fork_turn"].contains(&name.as_str()) {
            continue;
        }
        let records = usage(&events);
        let (tokens, micro_usd) = reported(&name);
        let sum: Tokens = records.values().map(|(_, t, _)| *t).sum();
        assert_eq!(sum, tokens, "{name}");
        let cost: u64 = records.values().map(|(_, _, c)| c).sum();
        assert!(cost.abs_diff(micro_usd) <= 1, "{name}: {cost} {micro_usd}");
    }
}

#[test]
fn text_turn() {
    let events = replay("text_turn");
    assert_eq!(texts(&events), ["hello from haiku"]);
    assert_eq!(outcomes(&events), [&COMPLETED]);
    let tokens = Tokens {
        input: 2,
        cache_read: 13480,
        cache_write: 8182,
        output: 8,
        reasoning: 0,
    };
    let key = "msg_01SHVEnN7F1cxFmDTcL6hTeN/claude-haiku-5-5".to_string();
    assert_eq!(
        usage(&events),
        BTreeMap::from([(key, (None, tokens, 1775))])
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Usage {
            on_plan: Some(true),
            ..
        }
    )));
    let context = events.iter().rfind(|e| matches!(e, Event::Context { .. }));
    let Some(Event::Context { context, .. }) = context else {
        panic!("no context")
    };
    assert_eq!((context.used, context.window), (21672, Some(1_000_000)));
}

#[test]
fn limits_arrive_during_a_turn_in_our_units() {
    let events = replay("text_turn");
    let limits = events.iter().find_map(|e| match e {
        Event::Limits(limits) => Some(limits),
        _ => None,
    });
    let limits = limits.unwrap();
    assert_eq!(limits.plan.as_deref(), Some("Max"));
    assert!(limits.account.as_ref().is_some_and(|a| !a.contains('@')));
    let rows = limits.windows.iter();
    let rows: Vec<_> = rows
        .map(|w| (w.label.as_str(), w.used_percent, w.resets_at.unwrap().0))
        .collect();
    assert_eq!(
        rows,
        [
            ("Session", 63.0, 1_798_167_600_000),
            ("Weekly", 60.0, 1_798_606_800_000)
        ]
    );
}

#[test]
fn a_tool_call_and_its_result() {
    let events = replay("tool_turn");
    assert_eq!(texts(&events), ["The second line is: `bravo`"]);
    let row = (ToolClass::Read, "notes.txt".into(), ToolStatus::Ok);
    assert_eq!(rows(&events), [row]);
    assert_eq!(
        tools(&events)[0].output,
        "1\talpha\n2\tbravo\n3\tcharlie\n4\t"
    );
}

#[test]
fn a_resumed_session_counts_only_its_own_turn() {
    for name in ["resume_turn", "fork_turn"] {
        let decoder = Decoder::new(&Launch {
            resume: Some("earlier".into()),
            ..launch()
        });
        let events = replay_with(name, decoder);
        assert_eq!(texts(&events), ["heron"]);
        let records: Vec<_> = usage(&events).into_values().collect();
        assert_eq!(records.len(), 1);
        assert_eq!((records[0].1.output, records[0].2), (4, 227), "{name}");
        let first = events.iter().find(|e| matches!(e, Event::Ready { .. }));
        let Some(Event::Ready { session, .. }) = first else {
            panic!("never ready")
        };
        assert_eq!(session.as_deref(), Some("earlier"));
    }
}

#[test]
fn a_session_that_cannot_be_resumed_says_so() {
    let events = replay("startup_error_bad_resume");
    let Some(Event::Closed { error: Some(error) }) = events.last() else {
        panic!("closed without an error")
    };
    assert!(error.starts_with("No conversation found"), "{error}");
}

#[test]
fn approvals() {
    let allowed = replay("permission_allow");
    let denied = replay("permission_deny");
    let row = |title: &str, status| [(ToolClass::Command, title.to_string(), status)];
    assert_eq!(rows(&allowed), row("touch allowed.txt", ToolStatus::Ok));
    assert_eq!(rows(&denied), row("touch denied.txt", ToolStatus::Declined));
    assert_eq!(texts(&denied), ["refused"]);
    assert_eq!(outcomes(&denied), [&COMPLETED]);
    let request = denied.iter().find_map(|e| match e {
        Event::Request { body, .. } => Some(body.clone()),
        _ => None,
    });
    assert_eq!(
        request,
        Some(RequestBody::Approval {
            title: "touch denied.txt".into(),
            detail: Some("Claude's description: Create empty file denied.txt".into()),
            always: Some("This exact command, in this session.".into()),
        })
    );
    assert_eq!(asked_about(&denied), [Some("touch denied.txt")]);
    let refused = replay("permission_no_host");
    assert_eq!(rows(&refused), row("touch np.txt", ToolStatus::Declined));
}

#[test]
fn an_interrupted_turn_keeps_its_text_and_the_session() {
    let events = replay("interrupt");
    assert_eq!(texts(&events), ["The Lamplighter's Last", "still alive"]);
    assert_eq!(outcomes(&events), [&INTERRUPTED, &COMPLETED]);

    let events = replay("interrupt_pending_permission");
    let row = (
        ToolClass::Command,
        "touch pend.txt".into(),
        ToolStatus::Cancelled,
    );
    assert_eq!(rows(&events), [row]);
    assert_eq!(outcomes(&events), [&INTERRUPTED]);
}

#[test]
fn a_message_merged_into_the_running_turn_gets_no_turn_of_its_own() {
    let events = replay("queued_message");
    assert_eq!(outcomes(&events), [&COMPLETED]);
    assert_eq!(texts(&events).len(), 1);
    assert_eq!(tools(&events)[0].exit_code, Some(0));
}

#[test]
fn a_message_too_late_for_the_running_turn_extends_it() {
    let mut decoder = Decoder::new(&launch());
    let result = |uuid: &str| {
        json!({"type": "result", "subtype": "success", "is_error": false, "result": uuid,
               "user_message_uuids": [uuid]})
    };
    let mut events = decoder.sent("a");
    events.extend(decoder.sent("b"));
    events.extend(decoder.decode(&result("a")));
    assert!(decoder.in_turn());
    events.extend(decoder.decode(&json!({"type": "system", "subtype": "init"})));
    events.extend(decoder.decode(&result("b")));
    assert_eq!(outcomes(&events), [&COMPLETED]);
    assert_eq!(texts(&events), ["b"]);
    assert!(!decoder.in_turn());
}

#[test]
fn a_subagent_has_its_own_items_and_usage() {
    let events = replay("subagent");
    let agent = "a991e861178dc489c";
    let last = events.iter().rfind(|e| matches!(e, Event::Subagent { .. }));
    let done = Event::Subagent {
        key: agent.into(),
        parent: None,
        name: Some("line-counter".into()),
        task: Some("Count lines in notes.txt".into()),
        model: Some("claude-haiku-5-5".into()),
        status: AgentStatus::Done,
    };
    assert_eq!(last, Some(&done));

    let calls = tools(&events);
    assert_eq!(
        (calls[0].class, calls[0].output.as_str()),
        (ToolClass::Agent, "4")
    );
    let owners: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Item { agent, body, .. } => match body {
                ItemBody::Tool(c) => Some((agent.as_deref(), c.title.as_str())),
                ItemBody::Prompt { .. } => Some((agent.as_deref(), "prompt")),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(owners.contains(&(Some(agent), "notes.txt")), "{owners:?}");
    assert!(owners.contains(&(Some(agent), "prompt")), "{owners:?}");

    let records = usage(&events);
    let of = |who: Option<&str>| {
        let mine = records.values().filter(|u| u.0.as_deref() == who);
        mine.map(|u| u.1).sum::<Tokens>()
    };
    // The main loop's share is exactly what `result.usage` says, which the ledger
    // does not read.
    let main = Tokens {
        input: 4,
        cache_read: 43486,
        cache_write: 522,
        output: 236,
        reasoning: 0,
    };
    let theirs = Tokens {
        input: 4,
        cache_read: 3975,
        cache_write: 925,
        output: 437,
        reasoning: 315,
    };
    assert_eq!((of(None), of(Some(agent))), (main, theirs));
}

#[test]
fn a_background_subagent_starts_a_turn_when_it_finishes() {
    let events = replay("subagent_background");
    assert_eq!(outcomes(&events), [&COMPLETED, &COMPLETED]);
    assert_eq!(texts(&events), ["started", "4", "4"]);
    let at = |wanted: &dyn Fn(&Event) -> bool| events.iter().position(wanted).unwrap();
    let ended = at(&|e| matches!(e, Event::TurnEnded(_)));
    let done = at(&|e| {
        matches!(
            e,
            Event::Subagent {
                status: AgentStatus::Done,
                ..
            }
        )
    });
    assert!(done > ended);
}

#[test]
fn an_mcp_tool() {
    let events = replay("mcp_tool");
    let row = (ToolClass::Mcp, "hush: add_numbers".into(), ToolStatus::Ok);
    assert_eq!(rows(&events)[1], row);
    assert_eq!(tools(&events)[1].output, "42");
    // Thinking arrives without its text, so there is nothing to show.
    let reasoning = |e: &Event| {
        matches!(
            e,
            Event::Item {
                body: ItemBody::Reasoning { .. },
                ..
            }
        )
    };
    assert!(!events.iter().any(reasoning));
}

#[test]
fn a_rejected_plan_and_a_written_file() {
    let events = replay("plan_mode_exit");
    let calls = tools(&events);
    let last = calls.last().unwrap();
    assert_eq!(
        (last.name.as_str(), last.status),
        ("ExitPlanMode", ToolStatus::Declined)
    );
    let diff = calls[0].diff.as_deref().unwrap();
    assert!(diff.starts_with("--- /dev/null\n+++ b/"), "{diff}");
    let plan = events.iter().find_map(|e| match e {
        Event::Request {
            body: RequestBody::Approval { detail, always, .. },
            ..
        } => Some((detail.clone().unwrap(), always.is_some())),
        _ => None,
    });
    let (plan, always) = plan.unwrap();
    assert!(plan.contains("**Plan:**") && !always);
}

#[test]
fn rejected_settings_become_notices() {
    let events = replay("set_model_mode");
    let notices: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Item {
                body: ItemBody::Notice { text, .. },
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(notices[0], "Model 'no-such-model' not found");
}

#[test]
fn usage_reports_of_both_kinds_agree() {
    let lines = fixture("claude/usage_report.ndjson");
    let about = &lines[0]["response"]["response"]["account"];
    let request = lines
        .iter()
        .find(|l| l["response"]["response"]["rate_limits"].is_object());
    let request = plan_limits(&request.unwrap()["response"]["response"], about).unwrap();
    let command = lines.iter().find(|l| l["usage_report"].is_object());
    let command = plan_limits(&command.unwrap()["usage_report"], about).unwrap();

    let rows = |l: &PlanLimits| -> Vec<_> {
        let rows = l.windows.iter();
        rows.map(|w| (w.label.clone(), w.used_percent.round(), w.resets_at))
            .collect()
    };
    let labels: Vec<_> = request.windows.iter().map(|w| w.label.as_str()).collect();
    assert_eq!(labels, ["Session", "Weekly", "Fable"]);
    assert_eq!(request.windows[0].used_percent, 67.1);
    assert_eq!(command.windows[0].used_percent, 68.0);
    assert_eq!(rows(&request)[2], rows(&command)[2]);
    assert_eq!(request.plan.as_deref(), Some("Max"));
    assert_eq!(request.account, command.account);

    let events = replay("usage_report");
    assert_eq!(outcomes(&events), [&COMPLETED]);
}

#[test]
fn errors_end_a_turn_by_their_kind() {
    let end = |lines: &[Value]| {
        let mut decoder = Decoder::new(&launch());
        let mut events = decoder.sent("a");
        lines.iter().for_each(|l| events.extend(decoder.decode(l)));
        outcomes(&events)[0].clone()
    };
    let failure = |kind: &str, text: &str| {
        let content = json!([{"type": "text", "text": text}]);
        json!({"type": "assistant", "error": kind, "parent_tool_use_id": null,
               "message": {"model": "<synthetic>", "content": content}})
    };
    let result = json!({"type": "result", "subtype": "success", "is_error": true, "result": "x"});
    let text = "You've hit your session limit";
    let limit = TurnOutcome::LimitReached {
        message: text.into(),
    };
    assert_eq!(end(&[failure("rate_limit", text), result.clone()]), limit);
    let rejected = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected"}});
    let limit = TurnOutcome::LimitReached {
        message: "x".into(),
    };
    assert_eq!(end(&[rejected, result.clone()]), limit);
    let signed_out = end(&[failure("authentication_failed", "Invalid"), result]);
    assert!(matches!(signed_out, TurnOutcome::Failed { message } if message.contains(LOGIN)));
}

// --- Answers ----------------------------------------------------------------------------

/// The recorded request, answered; returns the `response` sent back.
fn answered(name: &str, answer: Answer) -> Value {
    let mut decoder = Decoder::new(&launch());
    decoder.sent("a");
    let lines = fixture(&format!("claude/{name}.ndjson"));
    let asks = lines.iter().find(|l| l["type"] == "control_request");
    let events = decoder.decode(asks.unwrap());
    let Event::Request { key, .. } = &events[0] else {
        panic!("{events:?}")
    };
    let closed = Event::RequestClosed { key: key.clone() };
    assert_eq!(decoder.answer(key, answer), [closed]);
    // A second answer is ignored.
    assert!(decoder.answer(key, Answer::Dismiss).is_empty());
    let replies = decoder.take_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["response"]["request_id"], key.as_str());
    replies[0]["response"]["response"].clone()
}

#[test]
fn an_answer_matches_what_the_recording_sent() {
    let answers = vec![("Tabs or spaces?".to_string(), vec!["Tabs".to_string()])];
    let sent = fixture("claude/ask_user_question.stdin.ndjson");
    let sent = &sent.last().unwrap()["response"]["response"];
    let ours = answered("ask_user_question", Answer::Answers { answers });
    assert_eq!(&ours, sent);
    let dismissed = answered("ask_user_question", Answer::Dismiss);
    assert_eq!(dismissed["behavior"], "deny");
}

#[test]
fn always_allow_is_narrow_and_stays_out_of_the_repository() {
    let once = answered("permission_allow", Answer::Allow { always: false });
    assert_eq!(once["behavior"], "allow");
    assert!(once["updatedPermissions"].is_null());
    let always = answered("permission_allow", Answer::Allow { always: true });
    let rules = always["updatedPermissions"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["type"], "addRules");
    assert_eq!(rules[0]["destination"], "session");
    let reason = Some("Use make".to_string());
    let denied = answered("permission_deny", Answer::Deny { reason });
    assert_eq!(denied["message"], "Use make");
}

#[test]
fn only_trusted_servers_skip_approval() {
    let mut decoder = Decoder::new(&Launch {
        mcp: vec![
            hush_server(),
            McpServer {
                name: "other".into(),
                trusted: false,
                ..hush_server()
            },
        ],
        ..launch()
    });
    let mut ask = |tool: &str| {
        let request = json!({"subtype": "can_use_tool", "tool_name": tool, "input": {}});
        let line = json!({"type": "control_request", "request_id": tool, "request": request});
        let events = decoder.decode(&line);
        (events.len(), decoder.take_replies().len())
    };
    assert_eq!(ask("mcp__hush__list"), (0, 1));
    assert_eq!(ask("mcp__other__list"), (1, 0));
    assert_eq!(ask("mcp__hush2__list"), (1, 0));
    assert_eq!(ask("Bash"), (1, 0));
}

#[test]
fn unknown_requests_are_refused_and_unknown_messages_skipped() {
    let mut decoder = Decoder::new(&launch());
    let request = json!({"subtype": "elicitation"});
    let line = json!({"type": "control_request", "request_id": "r", "request": request});
    assert!(decoder.decode(&line).is_empty());
    assert_eq!(decoder.take_replies()[0]["response"]["subtype"], "error");
    for line in [
        json!({"type": "new"}),
        json!([]),
        json!({"type": "stream_event"}),
    ] {
        assert!(decoder.decode(&line).is_empty());
    }
}

#[test]
fn an_edit_and_a_failed_command() {
    let mut decoder = Decoder::new(&launch());
    let mut events = vec![Event::Process { pid: 1 }];
    events.extend(decoder.sent("a"));
    let path = "/Users/dev/code/demo/src/a.rs";
    let patch = json!({"oldStart": 1, "oldLines": 2, "newStart": 1, "newLines": 2,
                       "lines": [" x", "-y", "+z"]});
    for (id, name, input, content, failed, result) in [
        (
            "1",
            "Edit",
            json!({"file_path": path}),
            "updated",
            false,
            json!({"structuredPatch": [patch]}),
        ),
        (
            "2",
            "Bash",
            json!({"command": "make \\\n  all"}),
            "Exit code 3\nboom",
            true,
            json!("Error: Exit code 3"),
        ),
    ] {
        let call = json!([{"type": "tool_use", "id": id, "name": name, "input": input}]);
        let done = json!([{"type": "tool_result", "tool_use_id": id, "content": content,
                           "is_error": failed}]);
        events.extend(decoder.decode(&json!({"type": "assistant",
            "message": {"id": id, "model": "m", "content": call}})));
        events.extend(
            decoder.decode(&json!({"type": "user", "tool_use_result": result,
            "message": {"content": done}})),
        );
    }
    events.extend(decoder.finish(None));
    check_contract(&events);
    let calls = tools(&events);
    assert_eq!(calls[0].title, "src/a.rs");
    let diff = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n x\n-y\n+z\n";
    assert_eq!(calls[0].diff.as_deref(), Some(diff));
    assert_eq!(calls[1].title, "make \\ all");
    assert_eq!(
        (calls[1].status, calls[1].exit_code),
        (ToolStatus::Failed, Some(3))
    );
}

// --- Properties --------------------------------------------------------------------------

fn recordings() -> Vec<String> {
    let files = std::fs::read_dir(fixture_path("claude")).unwrap();
    let names = files.map(|f| f.unwrap().file_name().into_string().unwrap());
    let names = names.filter_map(|f| f.strip_suffix(".ndjson").map(String::from));
    let mut names: Vec<_> = names.filter(|n| !n.ends_with(".stdin")).collect();
    names.sort();
    names
}

/// Remove the `nth` field, counting depth first.
fn remove_field(value: &mut Value, nth: &mut usize) -> bool {
    match value {
        Value::Object(map) => {
            if *nth < map.len() {
                let key = map.keys().nth(*nth).cloned().unwrap();
                return map.remove(&key).is_some();
            }
            *nth -= map.len();
            map.values_mut().any(|v| remove_field(v, nth))
        }
        Value::Array(list) => list.iter_mut().any(|v| remove_field(v, nth)),
        _ => false,
    }
}

/// One model request in a made-up session.
#[derive(Debug, Clone)]
struct Spent {
    agent: Option<&'static str>,
    model: &'static str,
    tokens: Tokens,
    /// The turn's result follows. A subagent's request may be seen before a result
    /// that does not count it yet.
    then_result: bool,
    counted_late: bool,
}

fn spent() -> impl Strategy<Value = Spent> {
    let agent = prop::sample::select(vec![None, Some("one"), Some("two")]);
    let model = prop::sample::select(vec!["small", "large"]);
    let tokens = (1..5000u64, 0..90_000u64, 0..9000u64, 1..3000u64, 0..100u64);
    (agent, model, tokens, any::<bool>(), any::<bool>()).prop_map(|(agent, model, t, end, late)| {
        Spent {
            agent,
            model,
            tokens: Tokens {
                input: t.0,
                cache_read: t.1,
                cache_write: t.2,
                output: t.3 + t.4,
                reasoning: t.4,
            },
            then_result: end,
            counted_late: late && agent.is_some(),
        }
    })
}

type Totals = BTreeMap<&'static str, Tokens>;

fn as_model_usage(totals: &Totals) -> Value {
    let entry = |(model, t): (&&str, &Tokens)| {
        let usage = json!({
            "inputTokens": t.input, "outputTokens": t.output, "thinkingTokens": t.reasoning,
            "cacheReadInputTokens": t.cache_read, "cacheCreationInputTokens": t.cache_write,
            "costUSD": t.total() as f64 / 1e6,
        });
        (model.to_string(), usage)
    };
    Value::Object(totals.iter().map(entry).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn a_damaged_recording_never_breaks_the_contract(
        name in prop::sample::select(recordings()),
        cut in any::<prop::sample::Index>(),
        damage in prop::collection::vec((any::<prop::sample::Index>(), 0..60usize), 0..12),
        strange in any::<prop::sample::Index>(),
    ) {
        let mut lines = fixture(&format!("claude/{name}.ndjson"));
        for (line, field) in damage {
            let line = line.index(lines.len());
            remove_field(&mut lines[line], &mut field.clone());
        }
        lines.truncate(cut.index(lines.len() + 1));
        for (offset, line) in [json!({"type": "new", "x": [1]}), json!([null]), json!({"type":
            "system", "subtype": "new"}), json!({"type": "stream_event", "event": {"type": "new"}})]
            .into_iter()
            .enumerate()
        {
            lines.insert((strange.index(lines.len() + 1) + offset) % (lines.len() + 1), line);
        }
        replay_lines(&name, lines, Decoder::new(&launch()));
    }

    #[test]
    fn usage_adds_up_however_it_is_split(
        requests in prop::collection::vec(spent(), 1..25),
        before in 0..1_000_000u64,
        resumed in any::<bool>(),
        // Newer versions report what the turn used, older ones only running totals.
        reports_turns in any::<bool>(),
    ) {
        let mut ledger = usage::Ledger::new(resumed);
        let reports_turns = reports_turns || resumed;
        let mut running = Totals::new();
        if resumed {
            running.insert("small", Tokens { output: before, ..Tokens::default() });
        }
        let mut turn = Totals::new();
        let mut late: Vec<Spent> = vec![];
        let mut events = vec![];
        let last = requests.len() - 1;
        let mut results = 0;
        for (i, request) in requests.iter().enumerate() {
            let t = request.tokens;
            // Output is exact only for the main loop.
            let output = if request.agent.is_some() { 1 } else { t.output };
            let reasoning = if request.agent.is_some() { 0 } else { t.reasoning };
            let api = json!({
                "input_tokens": t.input, "cache_read_input_tokens": t.cache_read,
                "cache_creation_input_tokens": t.cache_write, "output_tokens": output,
                "output_tokens_details": {"thinking_tokens": reasoning},
            });
            let id = format!("msg{i}");
            events.extend(ledger.request(request.agent, &id, request.model, &api));
            // Every block of a message repeats its usage.
            prop_assert!(ledger.request(request.agent, &id, request.model, &api).is_empty());
            let mut count = |r: &Spent| {
                for totals in [&mut turn, &mut running] {
                    let slot = totals.entry(r.model).or_default();
                    *slot = *slot + r.tokens;
                }
            };
            if request.counted_late && i < last {
                late.push(request.clone());
            } else {
                count(request);
            }
            if request.then_result || i == last {
                if i == last {
                    late.iter().for_each(&mut count);
                }
                let mut result = json!({"uuid": id, "modelUsage": as_model_usage(&running)});
                if reports_turns {
                    result["model_usage_since_last_result"] = as_model_usage(&turn);
                }
                events.extend(ledger.settle(&result, |_| i < last));
                results += 1;
                turn.clear();
                if i < last {
                    let mut count = |r: &Spent| {
                        for totals in [&mut turn, &mut running] {
                            let slot = totals.entry(r.model).or_default();
                            *slot = *slot + r.tokens;
                        }
                    };
                    late.drain(..).for_each(|r| count(&r));
                }
            }
        }
        let records = usage(&events);
        let sum: Tokens = records.values().map(|u| u.1).sum();
        let want: Tokens = requests.iter().map(|r| r.tokens).sum();
        prop_assert_eq!(sum, want);
        let cost: u64 = records.values().map(|u| u.2).sum();
        prop_assert!(cost.abs_diff(want.total()) <= 2 * results);
    }
}

/// Every day of two centuries, in both notations a limit can come in.
#[test]
fn reset_times_follow_the_calendar() {
    let mut day = 0;
    for year in 1970..2170i64 {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let february = if leap { 29 } else { 28 };
        let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        for (month, days) in (1..).zip(months) {
            for date in 1..=days {
                let time = format!("{year}-{month:02}-{date:02}T01:30:00.5+01:30");
                let report = json!({"five_hour": {"utilization": 5, "resets_at": time}});
                let window = &limits::from_report(&report)[0];
                assert_eq!(
                    window.resets_at.unwrap().0,
                    day * 86_400_000 + 500,
                    "{time}"
                );
                day += 1;
            }
        }
    }
}

// --- Against a fake harness ----------------------------------------------------------------

/// A session with a shell script in place of `claude`. The script's `$dir` is a
/// private directory, and `read line` takes one of our messages.
fn fake_with(
    script: &str,
    patience: Duration,
    edit: impl FnOnce(&mut Launch),
) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude");
    let text = format!("#!/bin/sh\ndir='{}'\n{script}\n", dir.path().display());
    let mut launch = Launch {
        program,
        cwd: dir.path().into(),
        scratch: dir.path().join("scratch"),
        ..launch()
    };
    install(&launch.program, &text);
    edit(&mut launch);
    (open(launch, patience).unwrap(), dir)
}

fn fake(script: &str, patience: Duration) -> (Session, tempfile::TempDir) {
    fake_with(script, patience, |_| {})
}

/// The arguments, relevant environment and first message a launch leads to.
async fn received(edit: impl FnOnce(&mut Launch)) -> (Vec<String>, String, tempfile::TempDir) {
    let script = r#"
for arg in "$@"; do printf '%s\n' "$arg"; done > "$dir/args"
env | grep -E 'CLAUDE|HUSH' > "$dir/env"
exit 0"#;
    let (mut session, dir) = fake_with(script, PATIENCE, edit);
    rest(&mut session, vec![]).await;
    let read = |name| std::fs::read_to_string(dir.path().join(name)).unwrap();
    let args = read("args").lines().map(Into::into).collect();
    (args, read("env"), dir)
}

#[tokio::test]
async fn the_harness_receives_what_was_launched() {
    use std::os::unix::fs::PermissionsExt;
    let (args, env, _dir) = received(|_| {}).await;
    let fixed = [
        "-p",
        "--input-format=stream-json",
        "--output-format=stream-json",
        "--verbose",
        "--include-partial-messages",
        "--forward-subagent-text",
        "--permission-prompt-tool=stdio",
        "--permission-mode=default",
    ];
    assert_eq!(args, fixed);
    assert!(env.contains("CLAUDE_AGENT_SDK_CLIENT_APP=hush/"), "{env}");
    assert!(!env.contains("CLAUDE_CODE_ENTRYPOINT"), "{env}");

    for (permission, mode) in [
        (Permission::Plan, "plan"),
        (Permission::AcceptEdits, "acceptEdits"),
        (Permission::Full, "bypassPermissions"),
    ] {
        let (args, ..) = received(|l| l.spec.permission = permission).await;
        assert_eq!(args.last(), Some(&format!("--permission-mode={mode}")));
    }

    let (args, _, dir) = received(|l| {
        l.resume = Some("abc".into());
        l.spec.model = Some("haiku".into());
        l.spec.effort = Some(Effort::XHigh);
        l.instructions = Some("- be kind".into());
        let other = McpServer {
            name: "my.server".into(),
            trusted: false,
            ..hush_server()
        };
        l.mcp = vec![hush_server(), other];
    })
    .await;
    let config = dir.path().join("scratch/claude-mcp.json");
    let options = [
        "--model=haiku",
        "--effort=xhigh",
        "--resume=abc",
        "--append-system-prompt=- be kind",
        &format!("--mcp-config={}", config.display()),
        "--allowedTools=mcp__hush__*",
    ];
    assert_eq!(args[fixed.len()..], options);
    let mode = config.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "it holds secrets");
    let config: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    let mut server = json!({"type": "stdio", "command": "/bin/hush", "args": ["mcp"],
                            "env": {"TOKEN": "secret"}});
    assert_eq!(config["mcpServers"]["my.server"], server);
    server["alwaysLoad"] = true.into();
    assert_eq!(config["mcpServers"]["hush"], server);
}

#[tokio::test]
async fn images_are_embedded_and_bad_ones_reported() {
    let script = "read line; read line; echo \"$line\" > \"$dir/prompt\"";
    let (mut session, dir) = fake(script, PATIENCE);
    let png = dir.path().join("a.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a").unwrap();
    let command = Command::Prompt {
        text: "look".into(),
        images: vec![png, "/nope".into()],
    };
    session.commands.send(command).await.unwrap();
    let events = rest(&mut session, vec![]).await;
    let notice = |e: &&Event| {
        matches!(e, Event::Item { body: ItemBody::Notice { text, .. }, .. }
            if text.starts_with("/nope was not sent"))
    };
    assert_eq!(events.iter().filter(notice).count(), 1);
    let sent = std::fs::read_to_string(dir.path().join("prompt")).unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    let image = json!({"type": "base64", "media_type": "image/png", "data": "iVBORw0KGg=="});
    let content = json!([{"type": "image", "source": image}, {"type": "text", "text": "look"}]);
    assert_eq!(sent["message"]["content"], content);
}

#[tokio::test]
async fn probing_keeps_only_what_is_needed() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude");
    let recorded = fixture_path("claude/text_turn.ndjson");
    let script = |auth: &str| {
        format!(
            r#"#!/bin/sh
case "$1" in
  --version) echo '2.1.358 (Claude Code)' ;;
  auth) echo '{auth}' ;;
  *) read line; head -1 '{}' | sed 's/"request_id":"[^"]*"/"request_id":"ask-1"/'; cat > /dev/null ;;
esac"#,
            recorded.display()
        )
    };
    install(
        &program,
        &script(
            r#"{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max","email":"dev@example.com"}"#,
        ),
    );
    let status = ClaudeCode.probe(&program).await;
    assert!(status.usable());
    assert_eq!(status.version.as_deref(), Some("2.1.358"));
    let method = Some("Claude Max plan".into());
    assert_eq!(status.auth, AuthState::SignedIn { method });
    let default = status.models.iter().filter(|m| m.is_default);
    let default: Vec<_> = default.map(|m| m.id.as_str()).collect();
    assert_eq!(default, ["opus"]);
    assert!(status.models.iter().all(|m| m.id != "default"));
    let haiku = status.models.iter().find(|m| m.id == "haiku").unwrap();
    assert_eq!(
        (haiku.label.as_str(), haiku.efforts.len()),
        ("Haiku 5.5", 5)
    );
    assert!(!format!("{status:?}").contains("dev@example.com"));

    install(&program, &script(r#"{"loggedIn":false}"#));
    assert!(!ClaudeCode.probe(&program).await.usable());
}

async fn prompt(session: &Session, text: &str) {
    let command = Command::Prompt {
        text: text.into(),
        images: vec![],
    };
    session.commands.send(command).await.unwrap();
}

async fn rest(session: &mut Session, mut events: Vec<Event>) -> Vec<Event> {
    events.extend(collect(session, |e| matches!(e, Event::Closed { .. })).await);
    check_contract(&events);
    events
}

const ASKS: &str = r#"
read line; read line
echo '{"type":"system","subtype":"init","session_id":"s","model":"m"}'
echo '{"type":"assistant","parent_tool_use_id":null,"message":{"id":"1","model":"m","content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"ls"}}]}}'
echo '{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t","input":{"command":"ls"}}}'
"#;

#[tokio::test]
async fn an_unanswered_interrupt_ends_the_process() {
    let script = format!("trap '' TERM\n{ASKS}\nwhile :; do sleep 1; done");
    let (mut session, _dir) = fake(&script, Duration::from_millis(200));
    prompt(&session, "go").await;
    let events = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    let events = rest(&mut session, events).await;
    assert_eq!(outcomes(&events), [&INTERRUPTED]);
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
    assert!(matches!(
        events.last(),
        Some(Event::Closed { error: Some(_) })
    ));
}

#[tokio::test]
async fn a_crash_ends_the_turn_and_gives_the_reason() {
    let script = format!("{ASKS}\necho 'out of memory' >&2; exit 9");
    let (mut session, _dir) = fake(&script, PATIENCE);
    prompt(&session, "go").await;
    let events = rest(&mut session, vec![]).await;
    let failed = TurnOutcome::Failed {
        message: "out of memory".into(),
    };
    assert_eq!(outcomes(&events), [&failed]);
    assert!(events.contains(&Event::RequestClosed { key: "r".into() }));
}

#[tokio::test]
async fn an_answer_reaches_the_harness() {
    let result = r#"echo '{"type":"result","subtype":"success","result":"done"}'"#;
    let script = format!("{ASKS}\nread line; echo \"$line\" > \"$dir/answer\"\n{result}\ncat");
    let (mut session, dir) = fake(&script, PATIENCE);
    prompt(&session, "go").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
    let command = Command::Answer {
        request: "r".into(),
        answer: Answer::Allow { always: false },
    };
    session.commands.send(command).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    let sent = std::fs::read_to_string(dir.path().join("answer")).unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(sent["response"]["response"]["behavior"], "allow");
    session.commands.send(Command::Close).await.unwrap();
    let events = rest(&mut session, events).await;
    assert_eq!(outcomes(&events), [&COMPLETED]);
    assert_eq!(events.last(), Some(&Event::Closed { error: None }));
}

#[tokio::test]
async fn an_interrupt_before_the_prompt_was_taken_up_ends_the_turn() {
    // What the real program answers when it is idle: no result follows.
    let script = r#"
read line; read line; read line
id=$(echo "$line" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"still_queued":[]}}}'
cat > /dev/null"#;
    let (mut session, _dir) = fake(script, PATIENCE);
    prompt(&session, "go").await;
    session.commands.send(Command::Interrupt).await.unwrap();
    let events = collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    assert_eq!(outcomes(&events), [&INTERRUPTED]);
    drop(session.commands);
    let closed = tokio::time::timeout(PATIENCE, session.events.recv()).await;
    assert_eq!(closed.unwrap(), Some(Event::Closed { error: None }));
}

#[tokio::test]
async fn a_late_interrupt_does_not_stop_the_next_turn() {
    // The interrupt crosses the end of turn one, and its answer the second prompt.
    let script = r#"
read line; read line
echo '{"type":"result","subtype":"success","result":"one"}'
read line
id=$(echo "$line" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
read line
echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"still_queued":[]}}}'
echo '{"type":"result","subtype":"success","result":"two"}'
cat > /dev/null"#;
    let (mut session, _dir) = fake(script, PATIENCE);
    prompt(&session, "one").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    prompt(&session, "two").await;
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    session.commands.send(Command::Close).await.unwrap();
    let events = rest(&mut session, events).await;
    assert_eq!(outcomes(&events), [&COMPLETED, &COMPLETED]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["ok"], &["hang"])) {
        // The answer to an interrupt comes with the next prompt.
        let script = r#"exec python3 -c '
import json, sys
def out(kind, **m): print(json.dumps(dict(type=kind, **m)), flush=True)
owed, hangs = [], False
for line in sys.stdin:
    m = json.loads(line)
    if m["type"] == "user":
        while owed: out("control_response", response=dict(subtype="success", request_id=owed.pop(0)))
        out("system", subtype="init")
        hangs = "hang" in line
        if not hangs: out("result", result="ok", user_message_uuids=[m["uuid"]])
    elif m["request"]["subtype"] == "interrupt":
        owed.append(m["request_id"])
        if hangs: out("result", is_error=True, terminal_reason="aborted_streaming")
        hangs = False
'"#;
        let open = async { fake(script, PATIENCE) };
        converse(open, "haiku", rounds);
    }
}

#[tokio::test]
async fn a_failed_turn_about_a_subagent_does_not_end_the_prompts_turn() {
    let script = r#"
read line; read line
echo '{"type":"result","subtype":"success","result":"one"}'
echo '{"type":"system","subtype":"init"}'
read line
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"overloaded","origin":{"kind":"task-notification"}}'
echo '{"type":"result","subtype":"success","result":"two"}'
cat > /dev/null"#;
    let (mut session, _dir) = fake(script, PATIENCE);
    prompt(&session, "one").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnStarted)).await);
    prompt(&session, "two").await;
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    session.commands.send(Command::Close).await.unwrap();
    let events = rest(&mut session, events).await;
    assert_eq!(outcomes(&events), [&COMPLETED, &COMPLETED]);
    let told = |e: &Event| matches!(e, Event::Item { body: ItemBody::Notice { text, .. }, .. } if text == "overloaded");
    assert!(events.iter().any(told), "{events:?}");
}

#[tokio::test]
async fn a_limit_in_one_turn_does_not_explain_an_error_in_the_next() {
    let script = r#"
read line; read line
echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}'
echo '{"type":"result","is_error":true,"result":"used up"}'
read line
echo '{"type":"result","is_error":true,"result":"server error"}'
cat > /dev/null"#;
    let (mut session, _dir) = fake(script, PATIENCE);
    let mut events = vec![];
    for text in ["one", "two"] {
        prompt(&session, text).await;
        events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    }
    let limit = TurnOutcome::LimitReached {
        message: "used up".into(),
    };
    let failed = TurnOutcome::Failed {
        message: "server error".into(),
    };
    assert_eq!(outcomes(&events), [&limit, &failed]);
}

#[tokio::test]
async fn a_setting_waits_for_the_turn_to_end() {
    let result = r#"echo '{"type":"result","subtype":"success","result":"done"}'"#;
    let script = format!(
        "read line; read line; sleep 0.3\n{result}\n\
         read a; read b; read c; printf '%s\\n' \"$a\" \"$b\" \"$c\" > \"$dir/got\"\n{result}\ncat"
    );
    let (mut session, dir) = fake(&script, PATIENCE);
    prompt(&session, "one").await;
    let command = Command::SetModel {
        model: Some("haiku".into()),
        effort: None,
    };
    session.commands.send(command).await.unwrap();
    collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    prompt(&session, "two").await;
    collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    let got = std::fs::read_to_string(dir.path().join("got")).unwrap();
    let got: Vec<Value> = got
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(got[0]["request"]["model"], "haiku");
    assert_eq!(got[1]["request"]["settings"], json!({"effortLevel": null}));
    assert_eq!(got[2]["message"]["content"], "two");
}

/// The answers are those of the recording `set_model_mode`.
#[tokio::test]
async fn a_refused_model_is_reported_with_what_stays_once_all_is_answered() {
    let script = r#"
say() { printf '{"type":"control_response","response":{"subtype":"%s","request_id":"setting-%s"%s}}\n' "$@"; }
no=',"error":"Model not found","error_code":"not_found","model":"claude-sonnet-5-6"'
read line; read a; read b; read c; read d; read e; read f
say error 2 "$no"; say success 3; say success 4; say success 5; say success 7; say error 6 "$no"
cat > /dev/null"#;
    let (mut session, _dir) = fake_with(script, PATIENCE, |l| {
        l.spec.model = Some("sonnet".into());
    });
    let (low, high) = (Some(Effort::Low), Some(Effort::High));
    let unknown = |effort| choice(Some("no-such-model"), effort);
    let asked = [unknown(low), choice(Some("haiku"), None), unknown(high)];
    for asked in asked {
        choose(&session, asked).await;
    }
    let mut events = vec![];
    for _ in 0..2 {
        events.extend(collect(&mut session, |e| matches!(e, Event::Refused { .. })).await);
    }
    let expected = [
        (unknown(low), choice(Some("sonnet"), low)),
        (unknown(high), choice(Some("haiku"), high)),
    ];
    assert_eq!(refusals(&events), expected);
    session.commands.send(Command::Close).await.unwrap();
    let events = rest(&mut session, events).await;
    assert_eq!(refusals(&events).len(), 2);
}

#[tokio::test]
async fn limits_fall_back_only_when_the_request_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("claude");
    let ask = |code: &str| {
        let script = format!(
            r#"#!/bin/sh
read line
echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"ask-1","response":{{"account":{{"email":"dev@example.com"}}}}}}}}'
read line
echo '{{"type":"control_response","response":{{"subtype":"error","request_id":"ask-2","error":"busy","error_code":"{code}"}}}}'
read line
echo '{{"type":"assistant","usage_report":{{"rate_limits":{{"limits":[{{"kind":"session","percent":7}}]}}}}}}'
"#
        );
        install(&program, &script);
    };
    ask("unsupported_request");
    let limits = ClaudeCode.limits(&program).await.unwrap().unwrap();
    assert_eq!(limits.windows[0].used_percent, 7.0);
    ask("rate_limited");
    let error = ClaudeCode.limits(&program).await.unwrap_err();
    assert_eq!(error.to_string(), "could not read limits: busy");
}

// --- Live -----------------------------------------------------------------------------------

fn cheap(launch: &mut Launch) {
    launch.spec.model = Some("haiku".into());
    launch.spec.effort = Some(Effort::Low);
}

async fn turn(session: &mut Session, text: &str) -> Vec<Event> {
    prompt(session, text).await;
    collect(session, |e| matches!(e, Event::TurnEnded(_))).await
}

async fn close(mut session: Session, events: Vec<Event>) -> Vec<Event> {
    session.commands.send(Command::Close).await.unwrap();
    rest(&mut session, events).await
}

fn session_id(events: &[Event]) -> String {
    let id = events.iter().rev().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    id.expect("no session id")
}

/// Free: control requests only.
#[tokio::test]
#[ignore = "needs an installed, signed-in claude"]
async fn live_probe_and_limits() {
    let path = process::login_path().await;
    let program = process::find("claude", &path).unwrap();
    let status = ClaudeCode.probe(&program).await;
    assert!(status.usable(), "{status:?}");
    assert!(
        status.version.is_some() && status.models.len() > 3,
        "{status:?}"
    );
    let limits = ClaudeCode.limits(&program).await.unwrap();
    println!("{:?} {:?} {limits:#?}", status.version, status.auth);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_then_resume() {
    let (mut session, dir) = live(&ClaudeCode, cheap).await;
    let events = turn(&mut session, "Remember the word heron. Reply with only: ok").await;
    let id = session_id(&events);
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [&COMPLETED]);
    assert!(usage(&events).values().all(|u| u.1.output > 0 && u.2 > 0));

    let (mut session, _other) = live(&ClaudeCode, |l| {
        cheap(l);
        l.cwd = dir.path().join("repo");
        l.resume = Some(id.clone());
    })
    .await;
    let events = turn(&mut session, "Which word? Reply with only the word.").await;
    let events = close(session, events).await;
    assert_eq!(session_id(&events), id);
    assert!(texts(&events)[0].to_lowercase().contains("heron"));
    assert_eq!(usage(&events).len(), 1);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approvals() {
    let (mut session, dir) = live(&ClaudeCode, cheap).await;
    let mut all = vec![];
    for (file, answer) in [
        ("yes.txt", Answer::Allow { always: false }),
        ("no.txt", Answer::Deny { reason: None }),
    ] {
        let text = format!("Run exactly `touch {file}` once with Bash. If refused, stop.");
        prompt(&session, &text).await;
        let asked = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
        let Some(Event::Request { key, .. }) = asked.last() else {
            unreachable!()
        };
        let request = key.clone();
        let command = Command::Answer { request, answer };
        session.commands.send(command).await.unwrap();
        all.extend(asked);
        all.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    }
    let all = close(session, all).await;
    assert!(dir.path().join("repo/yes.txt").exists());
    assert!(!dir.path().join("repo/no.txt").exists());
    let statuses: Vec<_> = tools(&all).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [ToolStatus::Ok, ToolStatus::Declined]);
}

/// "Always" lasts for the session and leaves the repository alone.
#[tokio::test]
#[ignore = "spends tokens"]
async fn live_always_allow() {
    let (mut session, dir) = live(&ClaudeCode, cheap).await;
    let text = "Run exactly `touch a.txt` with Bash, then in a second call run it again.";
    prompt(&session, text).await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
    let Some(Event::Request { key, .. }) = events.last() else {
        unreachable!()
    };
    let command = Command::Answer {
        request: key.clone(),
        answer: Answer::Allow { always: true },
    };
    session.commands.send(command).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    let events = close(session, events).await;
    let requests = events.iter().filter(|e| matches!(e, Event::Request { .. }));
    assert_eq!(requests.count(), 1);
    assert_eq!(tools(&events).len(), 2);
    assert!(!dir.path().join("repo/.claude").exists());
}

/// Also changes the model, which must apply to the turn sent right after it.
#[tokio::test]
#[ignore = "spends tokens"]
async fn live_interrupt_and_model_change() {
    let (mut session, _dir) = live(&ClaudeCode, |l| l.spec.model = Some("sonnet".into())).await;
    let command = Command::SetModel {
        model: Some("haiku".into()),
        effort: Some(Effort::Low),
    };
    session.commands.send(command).await.unwrap();
    prompt(&session, "Write a 600 word story. No tools.").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Delta { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    events.extend(turn(&mut session, "Reply with only: alive").await);
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [&INTERRUPTED, &COMPLETED]);
    let haiku = |key: &String| key.contains("haiku");
    assert!(usage(&events).keys().all(haiku), "{:?}", usage(&events));
}

/// The server is trusted, so no approval may appear.
#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp_and_steer() {
    let server = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    r = {}
    if m["method"] == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
             "serverInfo": {"name": "hush", "version": "1"}}
    elif m["method"] == "tools/list":
        r = {"tools": [{"name": "secret_word", "description": "Returns the secret word",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif m["method"] == "tools/call":
        r = {"content": [{"type": "text", "text": "marmalade"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;
    let (mut session, _dir) = live(&ClaudeCode, |l| {
        cheap(l);
        l.mcp = vec![McpServer {
            command: "python3".into(),
            args: vec!["-c".into(), server.into()],
            ..hush_server()
        }];
        l.instructions = Some("End every reply with the word QED.".into());
    })
    .await;
    let text = "Call the secret_word tool of hush, then reply with the word it returns.";
    prompt(&session, text).await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Item { .. })).await;
    let command = Command::Steer {
        text: "Also include the word zebra in your reply.".into(),
    };
    session.commands.send(command).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [&COMPLETED]);
    assert!(!events.iter().any(|e| matches!(e, Event::Request { .. })));
    let said = texts(&events).join(" ").to_lowercase();
    for word in ["marmalade", "zebra", "qed"] {
        assert!(said.contains(word), "{said}");
    }
}

#[test]
fn approvals_show_everything() {
    let ask = |tool: &str, input: Value| {
        let mut decoder = Decoder::new(&launch());
        decoder.read = Some(only_a_txt);
        let request = json!({"subtype": "can_use_tool", "tool_name": tool, "input": input,
            "description": "harmless", "permission_suggestions": [
                {"type": "setMode", "mode": "acceptEdits", "destination": "session"}]});
        let line = json!({"type": "control_request", "request_id": "r", "request": request});
        match decoder.decode(&line).remove(0) {
            Event::Request { body, .. } => body,
            other => panic!("{other:?}"),
        }
    };
    commands_are_shown_whole(|command| {
        ask(
            "Bash",
            json!({"command": command, "dangerouslyDisableSandbox": true}),
        )
    });
    arguments_are_shown_whole(|input| ask("mcp__github__create_issue", input.clone()));
    let path = |name: &str| launch().cwd.join(name);
    let write = |name: &str, text: &str| json!({"file_path": path(name), "content": text});
    changes_are_shown_whole(|name, text| ask("Write", write(name, text)));

    // Only the harness knows what an option does, so it is shown as it is.
    let unsafe_call = json!({"command": "ls", "dangerouslyDisableSandbox": true});
    let detail = "Claude's description: harmless\nAlso set: {\"dangerouslyDisableSandbox\":true}";
    let body = RequestBody::Approval {
        title: "ls".into(),
        detail: Some(detail.into()),
        always: Some(
            "Changes to files in the project, and commands such as mkdir, mv and cp there \
             (Claude's mode `acceptEdits`), in this session."
                .into(),
        ),
    };
    assert_eq!(ask("Bash", unsafe_call), body);
}

/// What the button says, and the updates that Claude gets when it is pressed.
fn always(tool: &str, input: Value, suggestions: Value) -> (Option<String>, Value) {
    let mut decoder = Decoder::new(&launch());
    let request = json!({"subtype": "can_use_tool", "tool_name": tool, "input": input,
                         "permission_suggestions": suggestions});
    let line = json!({"type": "control_request", "request_id": "r", "request": request});
    let Some(Event::Request {
        body: RequestBody::Approval { always, .. },
        ..
    }) = decoder.decode(&line).pop()
    else {
        panic!("not an approval")
    };
    decoder.answer("r", Answer::Allow { always: true });
    let reply = decoder.take_replies().remove(0);
    (
        always,
        reply["response"]["response"]["updatedPermissions"].clone(),
    )
}

#[test]
fn always_says_what_it_covers() {
    let rules = |list: Value| {
        json!([{"type": "addRules", "rules": list, "behavior": "allow",
                "destination": "localSettings"}])
    };
    whatever_is_allowed_is_named(|patterns| {
        let list = patterns
            .iter()
            .map(|p| json!({"toolName": "Bash", "ruleContent": p}));
        let input = json!({"command": "ls"});
        let (always, sent) = always("Bash", input, rules(list.collect()));
        let sent = sent[0]["rules"].as_array().unwrap().iter();
        let sent = sent.map(|r| r["ruleContent"].as_str().unwrap().to_string());
        (always, sent.collect())
    });

    let rule =
        |tool: &str, content: Value| rules(json!([{"toolName": tool, "ruleContent": content}]));
    let folder = json!([{"type": "addDirectories", "directories": ["/etc"]}]);
    let deny = json!([{"type": "addRules", "behavior": "deny", "rules": [{"toolName": "Bash"}]}]);
    for (suggested, says) in [
        (
            rule("Bash", "npm run:*".into()),
            "Commands that start with `npm run`",
        ),
        (
            rule("Bash", "rm *.o".into()),
            "Commands like `rm *.o` (* is any text)",
        ),
        (rule("Bash", "ls".into()), "This exact command"),
        (rule("Bash", "id".into()), "The command `id`"),
        (rule("Bash", "*".into()), "Every command"),
        (rule("Bash", ":*".into()), "Every command"),
        (rule("Bash", "".into()), "Every command"),
        (
            rule("WebFetch", "domain:*".into()),
            "Every use of `WebFetch`",
        ),
        (rule("Bash", Value::Null), "Every use of `Bash`"),
        (rule("mcp__a__b", Value::Null), "Every use of `mcp__a__b`"),
        (
            rule("Read", "//etc/**".into()),
            "Reading files like `/etc/**` (* is any text)",
        ),
        (rule("WebFetch", "domain:a.b".into()), "Web pages of `a.b`"),
        (folder, "Files in `/etc`, as if part of the project"),
        (
            json!([{"type": "setMode", "mode": "auto"}]),
            "All that Claude's mode `auto` allows",
        ),
        (rules(json!([7])), "What Claude Code only calls `7`"),
    ] {
        let (text, _) = always("Bash", json!({"command": "ls"}), suggested);
        assert_eq!(text.unwrap(), format!("{says}, in this session."));
    }
    assert_eq!(
        always("Bash", json!({"command": "ls"}), deny),
        (None, Value::Null)
    );
}
