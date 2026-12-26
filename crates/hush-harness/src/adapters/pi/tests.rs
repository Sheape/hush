use super::{decode::Decoder, *};
use crate::{
    McpServer,
    approval::tests::*,
    testing::{
        asked_about, check_contract, choice, choose, collect, converse, fixture, install, live,
        refusals, rounds, texts,
    },
};
use hush_core::{
    request::{Answer, RequestBody},
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::Tokens,
};

use proptest::prelude::*;

const LUNA: &str = "openai-codex/gpt-6-luna";

/// Feed a recording through the decoder, both directions, as a whole session.
fn replay(name: &str) -> Vec<Event> {
    let mut decoder = Decoder::new(Path::new("/Users/dev/demo"));
    decoder.signed_in("openai-codex", Some(true));
    let mut events = vec![Event::Process { pid: 1 }];
    for line in fixture(&format!("pi/{name}.jsonl")) {
        let message = &line["msg"];
        if line["dir"] == "out" {
            events.extend(decoder.decode(message));
            continue;
        }
        match message["type"].as_str() {
            Some("prompt") => {
                events.extend(decoder.start_turn());
                decoder.prompt(message["message"].as_str().unwrap(), vec![]);
            }
            Some("compact") => {
                events.extend(decoder.start_turn());
                decoder.prompt("/compact", vec![]);
            }
            Some("abort") => decoder.interrupt(),
            Some("extension_ui_response") => {
                let answer = match message["confirmed"] == true {
                    true => Answer::Allow { always: false },
                    false => Answer::Deny { reason: None },
                };
                events.extend(decoder.answer(message["id"].as_str().unwrap(), &answer));
            }
            _ => {}
        }
    }
    events.extend(decoder.finish(failed("the recording stopped")));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    events
}

fn failed(message: &str) -> TurnOutcome {
    TurnOutcome::Failed {
        message: message.into(),
    }
}

fn outcomes(events: &[Event]) -> Vec<TurnOutcome> {
    let ends = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome.clone()),
        _ => None,
    });
    ends.collect()
}

/// The last version of every tool call.
fn tools(events: &[Event]) -> Vec<ToolCall> {
    let mut calls: Vec<ToolCall> = vec![];
    for event in events {
        if let Event::Item {
            body: ItemBody::Tool(call),
            ..
        } = event
        {
            match calls.iter_mut().find(|c| c.call_id == call.call_id) {
                Some(known) => *known = call.clone(),
                None => calls.push(call.clone()),
            }
        }
    }
    calls
}

fn notices(events: &[Event]) -> Vec<(NoticeLevel, &str)> {
    let notices = events.iter().filter_map(|e| match e {
        Event::Item {
            body: ItemBody::Notice { level, text },
            ..
        } => Some((*level, text.as_str())),
        _ => None,
    });
    notices.collect()
}

fn total(events: &[Event]) -> (Tokens, u64) {
    let usage = events.iter().filter_map(|e| match e {
        Event::Usage { tokens, cost, .. } => Some((*tokens, cost.map_or(0, |c| c.micro_usd))),
        _ => None,
    });
    usage.fold((Tokens::default(), 0), |sum, u| (sum.0 + u.0, sum.1 + u.1))
}

fn tokens(input: u64, cache_read: u64, output: u64) -> Tokens {
    Tokens {
        input,
        cache_read,
        output,
        ..Tokens::default()
    }
}

#[test]
fn every_recording_keeps_the_contract() {
    let dir = crate::testing::fixture_path("pi");
    let names = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    let names: Vec<_> = names
        .map(|p| p.file_stem().unwrap().to_str().unwrap().to_string())
        .collect();
    assert!(names.len() >= 17);
    for name in names {
        replay(&name);
    }
}

#[test]
fn text_turn() {
    let events = replay("text-turn");
    assert_eq!(texts(&events), ["pong"]);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    let usage: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, Event::Usage { .. }))
        .collect();
    let [
        Event::Usage {
            key,
            model,
            tokens: used,
            cost,
            on_plan,
            ..
        },
    ] = usage[..]
    else {
        panic!("{usage:?}")
    };
    assert_eq!(
        key,
        "resp_49ddc1dc88a8383e61d27cdc1cb8b0963c157dad0946beb40f"
    );
    assert_eq!(model, LUNA);
    assert_eq!(*used, tokens(1288, 0, 5));
    assert_eq!(cost.unwrap().micro_usd, 131);
    assert_eq!(*on_plan, Some(true));
}

#[test]
fn two_turns_add_up_to_what_pi_says() {
    let events = replay("two-turns");
    assert_eq!(texts(&events), ["ok", "42"]);
    // As in the recording's last `get_session_stats`.
    assert_eq!(total(&events).0, tokens(1319, 1289, 10));
    let context = events.iter().rev().find_map(|e| match e {
        Event::Context { context, .. } => Some(context.used),
        _ => None,
    });
    assert_eq!(context, Some(1321));
}

#[test]
fn tool_turn() {
    let events = replay("tool-turn");
    let calls = tools(&events);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].title, "echo hello > a.txt; cat a.txt");
    assert_eq!(calls[0].class, ToolClass::Command);
    assert_eq!(calls[0].output, "hello\n");
    assert_eq!(calls[0].exit_code, Some(0));
    assert_eq!(calls[1].title, "a.txt");
    assert_eq!(calls[1].class, ToolClass::Edit);
    let diff = "--- a.txt\n+++ a.txt\n@@ -1,1 +1,1 @@\n-hello\n+bye\n";
    assert_eq!(calls[1].diff.as_deref(), Some(diff));
    assert!(calls.iter().all(|c| c.status == ToolStatus::Ok));
    assert_eq!(texts(&events), ["done"]);
    assert_eq!(total(&events).0, tokens(1316 + 46 + 57, 1313 + 1356, 68));
}

#[test]
fn steering_stays_in_one_turn() {
    let events = replay("steer");
    assert_eq!(texts(&events), ["steered", "followed"]);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
}

#[test]
fn aborts_end_as_interrupted() {
    for name in ["abort", "abort-text", "abort-queued"] {
        assert_eq!(
            outcomes(&replay(name)),
            [TurnOutcome::Interrupted],
            "{name}"
        );
    }
    let calls = tools(&replay("abort"));
    assert_eq!(calls[0].status, ToolStatus::Cancelled);
    let numbers = texts(&replay("abort-text"));
    assert!(numbers[0].ends_with("\n15\n16"), "{numbers:?}");
}

#[test]
fn an_abort_closes_the_open_dialog() {
    let events = replay("abort-pending-approval");
    let closed = events
        .iter()
        .filter(|e| matches!(e, Event::RequestClosed { .. }));
    assert_eq!(closed.count(), 1);
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
}

#[test]
fn gate_declines_and_allows() {
    let events = replay("hush-gate");
    let asked: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Request { body, .. } => Some(body.clone()),
            _ => None,
        })
        .collect();
    let approval = |title: &str, detail: Option<&str>, always: &str| RequestBody::Approval {
        title: title.into(),
        detail: detail.map(Into::into),
        always: Some(always.into()),
    };
    let sum = "{\n  \"a\": 20,\n  \"b\": 22\n}";
    assert_eq!(
        asked,
        [
            approval("echo hi", None, "This exact command, in this session."),
            approval(
                "demo: add",
                Some(sum),
                "Every use of `mcp__demo__add`, whatever it is given, in this session."
            ),
        ]
    );
    assert_eq!(asked_about(&events), [Some("echo hi"), Some("demo: add")]);
    let calls = tools(&events);
    assert_eq!(calls[0].status, ToolStatus::Declined);
    assert_eq!(calls[1].status, ToolStatus::Ok);
    assert_eq!(calls[1].class, ToolClass::Mcp);
    assert_eq!(calls[1].output, "42");
    assert_eq!(texts(&events), ["42"]);
}

#[test]
fn a_provider_error_fails_the_turn() {
    let events = replay("bad-model-turn");
    let error = "Codex error: The 'no-such-model' model is not supported when using Codex with a \
                 ChatGPT account.";
    assert_eq!(outcomes(&events), [failed(error)]);
    assert_eq!(total(&events).0.total(), 0);
}

#[test]
fn thinking_and_a_refused_compaction() {
    let events = replay("thinking-image-compact");
    let thought = events.iter().find_map(|e| match e {
        Event::Item {
            body: ItemBody::Reasoning { text },
            streaming: false,
            ..
        } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(thought, Some("**Counting primes below 60**"));
    assert_eq!(texts(&events), ["Red; there are 17 primes below 60."]);
    let refused = failed("Nothing to compact (session too small)");
    assert_eq!(outcomes(&events), [TurnOutcome::Completed, refused]);
}

#[test]
fn extension_noise_is_reduced_to_notices() {
    let events = replay("extension-noise");
    assert_eq!(
        notices(&events),
        [
            (
                NoticeLevel::Warning,
                "Example extension 1: started\n  detail line"
            ),
            (
                NoticeLevel::Info,
                "Example extension 2: started\n  detail line"
            ),
        ]
    );
}

#[test]
fn switching_sessions_is_announced() {
    let events = replay("resume-fork");
    let ids: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Ready { session, model } => Some((session.clone(), model.clone().unwrap())),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert!(ids.iter().all(|(id, model)| id.is_some() && model == LUNA));
}

/// A decoder inside a turn, and the dialog `extension.ts` would raise.
fn asking(tool: &str, input: Value) -> (Decoder, Value) {
    let mut decoder = Decoder::new(Path::new("/repo"));
    decoder.start_turn();
    let call = json!({"call": "c1", "tool": tool, "input": input}).to_string();
    let dialog = json!({"type": "extension_ui_request", "id": "d1", "method": "confirm",
                        "title": "hush:approval", "message": call});
    (decoder, dialog)
}

#[test]
fn always_allow_covers_the_same_command_only() {
    let (mut decoder, dialog) = asking("bash", json!({"command": "ls"}));
    assert_eq!(decoder.decode(&dialog).len(), 1);
    decoder.answer("d1", &Answer::Allow { always: true });
    decoder.outbox.clear();
    assert_eq!(decoder.decode(&dialog), []);
    let yes = json!({"type": "extension_ui_response", "id": "d1", "confirmed": true});
    assert_eq!(decoder.outbox, [yes]);
    let (_, other) = asking("bash", json!({"command": "rm -r x"}));
    assert_eq!(decoder.decode(&other).len(), 1);
}

#[test]
fn a_reason_for_declining_reaches_the_model() {
    let (mut decoder, dialog) = asking("write", json!({"path": "/repo/a", "content": ""}));
    let Event::Request { body, .. } = &decoder.decode(&dialog)[0] else {
        panic!()
    };
    assert!(matches!(body, RequestBody::Approval { title, .. } if title == "write a"));
    let reason = Some("use b".into());
    decoder.answer("d1", &Answer::Deny { reason });
    assert_eq!(decoder.outbox[0]["confirmed"], false);
    let steer = json!({"type": "steer", "message": "The user declined the write call: use b"});
    assert_eq!(decoder.outbox[1], steer);
}

#[test]
fn extension_questions_are_answered_by_value() {
    let mut decoder = Decoder::new(Path::new("/repo"));
    let events = decoder.decode(
        &json!({"type": "extension_ui_request", "id": "d1", "method": "select",
                "title": "\u{1b}[1mPick\u{1b}[0m", "options": ["a", "b"], "timeout": 500}),
    );
    let Event::Request {
        body: RequestBody::Question { questions },
        ..
    } = &events[0]
    else {
        panic!("{events:?}")
    };
    assert_eq!(questions[0].text, "Pick");
    assert_eq!(
        decoder.expiring,
        [("d1".into(), Duration::from_millis(500))]
    );
    let answers = vec![(questions[0].key.clone(), vec!["b".into()])];
    decoder.answer("d1", &Answer::Answers { answers });
    assert_eq!(decoder.outbox[0]["value"], "b");
}

#[test]
fn risky_providers() {
    let risk = |provider: &str, oauth| provider::risk(provider, oauth);
    for id in ["antigravity", "antigravity-2", "google-gemini-cli"] {
        assert!(matches!(risk(id, None), Some(Risk::Prohibited(_))), "{id}");
    }
    let unendorsed = |r| matches!(r, Some(Risk::Unendorsed(_)));
    assert!(unendorsed(risk("anthropic", Some(true))));
    assert!(unendorsed(risk("github-copilot", Some(true))));
    assert!(risk("anthropic", Some(false)).is_none());
    assert!(risk("google-ai-ultra", Some(true)).is_none());
}

#[test]
fn a_route_to_a_prohibited_provider_stops_the_turn() {
    let mut decoder = Decoder::new(Path::new("/repo"));
    decoder.start_turn();
    decoder.decode(&json!({"type": "agent_start"}));
    decoder.decode(&json!({"type": "message_start",
        "message": {"role": "assistant", "provider": "antigravity", "timestamp": 5}}));
    assert_eq!(decoder.outbox[0]["type"], "clear_queue");
    assert_eq!(decoder.outbox[1]["type"], "abort");
    let events = decoder.decode(&json!({"type": "agent_settled", "aborted": true}));
    let [TurnOutcome::Failed { message }] = &outcomes(&events)[..] else {
        panic!("{events:?}")
    };
    assert!(message.contains("Google's terms forbid"));
}

fn launch(dir: &Path, edit: impl FnOnce(&mut Launch)) -> Launch {
    let mut launch = Launch {
        program: "pi".into(),
        cwd: dir.into(),
        spec: AgentSpec {
            harness: HarnessKind::Pi,
            model: None,
            effort: None,
            permission: Permission::Ask,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: dir.join("scratch"),
        helper: PathBuf::new(),
    };
    edit(&mut launch);
    launch
}

/// The arguments after the ones every session has, and the extension's settings.
fn prepared(edit: impl FnOnce(&mut Launch)) -> (Vec<String>, Value, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(dir.path(), edit);
    let args = prepare(&mut launch).unwrap();
    let extension = dir.path().join("scratch/hush-pi.ts");
    assert!(extension.exists());
    let common = ["--mode", "rpc", "--extension", extension.to_str().unwrap()];
    assert_eq!(args[..4], common);
    let (name, config) = launch.env.last().unwrap();
    assert_eq!(name, "HUSH_PI_CONFIG");
    let config = serde_json::from_str(config).unwrap();
    (args[4..].to_vec(), config, dir)
}

#[test]
fn command_line_for_a_new_session() {
    let (args, config, _dir) = prepared(|_| {});
    assert!(args.is_empty());
    assert_eq!(config["permission"], "ask");
    assert_eq!(config["mcp"], json!([]));
}

#[test]
fn command_line_with_everything() {
    let server = McpServer {
        name: "hush".into(),
        command: "hushd".into(),
        args: vec!["mcp".into()],
        env: vec![("TOKEN".into(), "t".into())],
        trusted: true,
    };
    let (args, config, dir) = prepared(|l| {
        l.resume = Some("abc".into());
        l.spec.model = Some(LUNA.into());
        l.spec.effort = Some(Effort::None);
        l.instructions = Some("Be brief.".into());
        l.mcp = vec![server];
    });
    let file = dir.path().join("scratch/hush-instructions.md");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Be brief.");
    let expected = [
        "--append-system-prompt",
        file.to_str().unwrap(),
        "--session",
        "abc",
        "--model",
        LUNA,
        "--thinking",
        "off",
    ];
    assert_eq!(args, expected);
    let mcp = json!([{"name": "hush", "command": "hushd", "args": ["mcp"],
                      "env": {"TOKEN": "t"}, "trusted": true}]);
    assert_eq!(config["mcp"], mcp);
}

#[test]
fn every_permission_reaches_the_extension() {
    for (permission, name) in [
        (Permission::Plan, "plan"),
        (Permission::Ask, "ask"),
        (Permission::AcceptEdits, "accept_edits"),
        (Permission::Full, "full"),
    ] {
        let (args, config, _dir) = prepared(|l| l.spec.permission = permission);
        assert_eq!(config["permission"], name);
        let has_prompt = args.contains(&"--append-system-prompt".into());
        assert_eq!(has_prompt, permission == Permission::Plan);
    }
}

#[test]
fn models_list_the_levels_pi_would_accept() {
    let lines = fixture("pi/state-and-models.jsonl");
    let data = |command: &str| {
        let answer = lines
            .iter()
            .find(|l| l["dir"] == "out" && l["msg"]["command"] == command);
        answer.unwrap()["msg"]["data"].clone()
    };
    let state = data("get_state");
    let info = model_info(&state["model"], &state).unwrap();
    assert_eq!(info.id, LUNA);
    assert_eq!(info.label, "GPT-6 Luna (openai-codex)");
    assert_eq!(info.efforts, EFFORTS);
    assert_eq!(info.default_effort, Some(Effort::Low));
    assert!(info.is_default);

    let mut model = json!({"provider": "p", "id": "m", "reasoning": true,
                           "thinkingLevelMap": {"off": null}});
    let info = model_info(&model, &state).unwrap();
    use Effort::*;
    assert_eq!(info.efforts, [Minimal, Low, Medium, High]);
    model["reasoning"] = false.into();
    assert_eq!(model_info(&model, &state).unwrap().efforts, []);
}

#[test]
fn versions_before_the_login_fix_are_too_old() {
    assert!(is_too_old("1.5.0"));
    assert!(is_too_old("0.99.3"));
    assert!(!is_too_old("1.5.1"));
    assert!(!is_too_old("1.11.0"));
    assert!(!is_too_old("nightly"));
}

/// Stands in for pi. What it does depends on the prompt.
const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
if sys.argv[1] == "auth":
    print(json.dumps({"status": "ready", "authType": os.environ.get("AUTH", "api_key")}))
    sys.exit()
def out(**m): print(json.dumps(m), flush=True)
provider, model = os.environ.get("MODEL", "openai/m").split("/")
level = "low"
if "GATE" in os.environ:
    out(type="extension_ui_request", id="g", method="setStatus", statusKey="hush:gate", statusText=os.environ["GATE"])
def bash(): out(type="tool_execution_start", toolCallId="t", toolName="bash", args={"command": "ls"})
running = False
def start():
    global running
    running = True; out(type="agent_start")
def settle(aborted=False):
    global running
    if running: out(type="agent_settled", aborted=aborted)
    running = False
stubborn, owed, asking = False, None, False
for line in sys.stdin:
    m = json.loads(line)
    kind = m["type"]
    def reply(**data): out(type="response", id=m.get("id"), command=kind, success=True, data=data)
    if owed and kind in ("set_model", "prompt"): out(**owed); owed = None
    if kind == "get_state":
        reply(model={"provider": provider, "id": model}, thinkingLevel=level, sessionId="s1", messageCount=0)
    elif kind == "set_model":
        if m["modelId"] == "nope": out(type="response", id=m["id"], command=kind, success=False, error="Model not found")
        else: provider, model = m["provider"], m["modelId"]; reply()
    elif kind == "get_available_thinking_levels": reply(levels=["off", "low", "high"])
    elif kind == "set_thinking_level": level = m["level"]; reply()
    elif kind == "prompt":
        text = m["message"]
        if text == "/command": reply(disposition="handled"); continue
        if text == "crossed": start(); settle()
        reply(disposition="started")
        start()
        if text == "crash": bash(); print("TypeError: boom\nnoise", file=sys.stderr); sys.exit(3)
        elif text == "ask":
            bash(); asking = True
            out(type="extension_ui_request", id="d", method="confirm", title="hush:approval",
                message=json.dumps({"call": "t", "tool": "bash", "input": {"command": "ls"}}))
        elif text == "hang": bash()
        elif text == "stuck": bash(); stubborn = True
        else:
            out(type="message_start", message={"role": "assistant", "provider": provider, "timestamp": 1})
            out(type="message_end", message={"role": "assistant", "stopReason": "stop",
                "content": [{"type": "text", "text": "unstreamed"}]})
            settle()
    elif kind == "extension_ui_response" and asking:
        asking = False
        out(type="tool_execution_end", toolCallId="t", toolName="bash", isError=False,
            result={"content": [{"type": "text", "text": str(m.get("confirmed"))}]})
        settle()
    elif kind == "abort" and not stubborn:
        asking = False; settle(True); owed = {"type": "response", "id": m.get("id"), "command": kind, "success": True}
"#;

async fn fake(
    env: &[(&str, &str)],
    edit: impl FnOnce(&mut Launch),
) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("pi");
    install(&program, FAKE);
    let launch = launch(dir.path(), |l| {
        l.program = program;
        l.env = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        edit(l);
    });
    (Pi.open(launch).await.unwrap(), dir)
}

async fn prompt(session: &Session, text: &str) {
    let text = text.into();
    let command = Command::Prompt {
        text,
        images: vec![],
    };
    session.commands.send(command).await.unwrap();
}

fn is_turn_end(event: &Event) -> bool {
    matches!(event, Event::TurnEnded(_))
}

fn is_closed(event: &Event) -> bool {
    matches!(event, Event::Closed { .. })
}

/// Close the session and return all its events, checked.
async fn close(mut session: Session, mut events: Vec<Event>) -> Vec<Event> {
    session.commands.send(Command::Close).await.unwrap();
    events.extend(collect(&mut session, is_closed).await);
    check_contract(&events);
    events
}

#[tokio::test]
async fn a_crash_ends_the_turn_and_the_session() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    prompt(&session, "crash").await;
    let events = collect(&mut session, is_closed).await;
    check_contract(&events);
    let error = "pi exited with code 3: TypeError: boom";
    assert_eq!(outcomes(&events), [failed(error)]);
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
    let error = Some(error.into());
    assert_eq!(events.last(), Some(&Event::Closed { error }));
}

#[tokio::test]
async fn an_approval_is_passed_on() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    prompt(&session, "ask").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
    let answer = Command::Answer {
        request: "d".into(),
        answer: Answer::Allow { always: false },
    };
    session.commands.send(answer).await.unwrap();
    events.extend(collect(&mut session, is_turn_end).await);
    let events = close(session, events).await;
    assert_eq!(tools(&events)[0].output, "True");
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
}

#[tokio::test]
async fn interrupts_with_and_without_an_answer() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    let is_tool = |e: &Event| matches!(e, Event::Item { .. });
    prompt(&session, "hang").await;
    let mut events = collect(&mut session, is_tool).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, is_turn_end).await);
    prompt(&session, "stuck").await;
    events.extend(collect(&mut session, is_tool).await);
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, is_closed).await);
    check_contract(&events);
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Interrupted, TurnOutcome::Interrupted]
    );
    let error = Some("pi did not stop when asked to.".into());
    assert_eq!(events.last(), Some(&Event::Closed { error }));
}

#[tokio::test]
async fn a_late_answer_to_an_interrupt_does_not_stop_the_next_turn() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    prompt(&session, "hang").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Item { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, is_turn_end).await);
    // pi answers while hush still sets up the turn.
    let model = Command::SetModel {
        model: Some("openai/b".into()),
        effort: None,
    };
    session.commands.send(model).await.unwrap();
    prompt(&session, "hi").await;
    events.extend(collect(&mut session, is_turn_end).await);
    let events = close(session, events).await;
    let ends = [TurnOutcome::Interrupted, TurnOutcome::Completed];
    assert_eq!(outcomes(&events), ends);
}

#[tokio::test]
async fn a_run_an_extension_started_does_not_end_the_prompts_turn() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    prompt(&session, "crossed").await;
    let events = collect(&mut session, is_turn_end).await;
    assert_eq!(texts(&events), ["unstreamed"]);
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["hi", "crossed", "/command", "ask"], &["hang"])) {
        converse(fake(&[("GATE", "ask")], |_| {}), "openai/b", rounds);
    }
}

#[tokio::test]
async fn text_that_was_not_streamed_and_a_handled_command() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    let mut events = vec![];
    for text in ["hi", "/command"] {
        prompt(&session, text).await;
        events.extend(collect(&mut session, is_turn_end).await);
    }
    let events = close(session, events).await;
    assert_eq!(texts(&events), ["unstreamed"]);
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Completed, TurnOutcome::Completed]
    );
}

/// The outcome of one prompt and the notices around it.
async fn try_prompt(env: &[(&str, &str)], edit: impl FnOnce(&mut Launch)) -> (TurnOutcome, String) {
    let (mut session, _dir) = fake(env, edit).await;
    prompt(&session, "hi").await;
    let events = collect(&mut session, is_turn_end).await;
    let events = close(session, events).await;
    let notices: Vec<_> = notices(&events).into_iter().map(|(_, t)| t).collect();
    (outcomes(&events).remove(0), notices.join("\n"))
}

#[tokio::test]
async fn no_prompt_without_the_gate() {
    for env in [&[][..], &[("GATE", "accept_edits")]] {
        let (outcome, _) = try_prompt(env, |_| {}).await;
        assert!(
            matches!(&outcome, TurnOutcome::Failed { message } if message.contains("extension")),
            "{outcome:?}"
        );
    }
}

#[tokio::test]
async fn providers_are_judged_before_the_first_prompt() {
    let env = |model| [("GATE", "ask"), ("AUTH", "oauth"), ("MODEL", model)];
    let (outcome, notice) = try_prompt(&env("antigravity/x"), |_| {}).await;
    assert!(matches!(outcome, TurnOutcome::Failed { message } if message == notice));
    let (outcome, notice) = try_prompt(&env("anthropic/x"), |_| {}).await;
    assert_eq!(outcome, TurnOutcome::Completed);
    assert!(notice.contains("Claude subscription"), "{notice}");
}

#[tokio::test]
async fn unknown_models_and_levels_are_noticed() {
    let gate = [("GATE", "ask")];
    let (outcome, _) = try_prompt(&gate, |l| l.spec.model = Some("openai/other".into())).await;
    assert_eq!(outcome, failed("pi does not offer the model openai/other."));
    let (outcome, notice) = try_prompt(&gate, |l| l.spec.effort = Some(Effort::Max)).await;
    assert_eq!(outcome, TurnOutcome::Completed);
    let expected = r#"openai/m has no thinking level "max", so pi uses "low"."#;
    assert_eq!(notice, expected);
}

#[tokio::test]
async fn the_model_changes_with_the_next_prompt() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    let mut events = vec![];
    for (model, effort) in [("openai/b", Effort::High), ("openai/nope", Effort::Max)] {
        let (model, effort) = (Some(model.into()), Some(effort));
        let command = Command::SetModel { model, effort };
        session.commands.send(command).await.unwrap();
        prompt(&session, "hi").await;
        events.extend(collect(&mut session, is_turn_end).await);
    }
    let events = close(session, events).await;
    let refused = failed("pi does not offer the model openai/nope, so it stays with openai/b.");
    assert_eq!(outcomes(&events), [TurnOutcome::Completed, refused]);
    let models: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Ready { model, .. } => model.as_deref(),
            _ => None,
        })
        .collect();
    assert!(models.contains(&"openai/b"), "{models:?}");
    assert_eq!(notices(&events), []);
}

#[tokio::test]
async fn a_choice_pi_does_not_take_is_reported_with_what_stays() {
    let (mut session, _dir) = fake(&[("GATE", "ask")], |_| {}).await;
    let (high, max) = (Some(Effort::High), Some(Effort::Max));
    let b = |effort| choice(Some("openai/b"), effort);
    let nope = choice(Some("openai/nope"), max);
    let mut events = vec![];
    for asked in [
        Some(nope.clone()),
        Some(b(high)),
        Some(nope.clone()),
        // The user has seen by now that `b` stays, so it gets the next prompt.
        None,
        Some(b(max)),
        Some(choice(None, None)),
    ] {
        if let Some(asked) = asked {
            choose(&session, asked).await;
        }
        prompt(&session, "hi").await;
        events.extend(collect(&mut session, is_turn_end).await);
    }
    let events = close(session, events).await;
    let expected = [
        (nope.clone(), choice(None, None)),
        (nope, b(high)),
        (b(max), b(high)),
        (choice(None, None), b(high)),
    ];
    assert_eq!(refusals(&events), expected);
    let completed: Vec<_> = outcomes(&events)
        .iter()
        .map(|o| *o == TurnOutcome::Completed)
        .collect();
    assert_eq!(completed, [false, true, false, true, true, true]);
    assert_eq!(notices(&events).len(), 2);
}

/// Runs `extension.ts` outside pi and prints what its gate decides.
const GATE_CHECK: &str = r#"
import { mkdirSync, symlinkSync, writeFileSync } from "node:fs";
const [extension, root] = process.argv.slice(2);
mkdirSync(`${root}/repo/.git`, { recursive: true });
symlinkSync("/etc", `${root}/repo/out`);
symlinkSync(`${root}/later`, `${root}/repo/dangling`);
symlinkSync(".git", `${root}/repo/git`);
writeFileSync(`${root}/repo/a`, "");
const verdicts = {};
for (const permission of ["plan", "ask", "accept_edits", "full"]) {
  delete globalThis.__hush;
  process.env.HUSH_PI_CONFIG = JSON.stringify({ permission, version: "0", mcp: [] });
  const handlers = {};
  (await import(extension)).default({ on: (name, handler) => (handlers[name] = handler) });
  if (process.env.HUSH_PI_CONFIG !== undefined) throw new Error("the settings leak");
  const run = async (toolName, input, confirm) => {
    let asked = false;
    const ui = { confirm: async () => ((asked = true), confirm()) };
    const result = await handlers.tool_call({ toolCallId: "1", toolName, input }, { cwd: `${root}/repo`, ui });
    return asked ? (result?.block ? "asked, blocked" : "asked, ran") : result?.block ? "blocked" : "ran";
  };
  const yes = async () => true;
  verdicts[permission] = [
    await run("read", { path: "a" }, yes),
    await run("bash", { command: "ls" }, yes),
    await run("bash", { command: "ls" }, async () => false),
    await run("bash", { command: "ls" }, async () => { throw new Error("no"); }),
    await run("bash", { command: "ls" }, async () => undefined),
  ].join("; ");
  if (permission === "accept_edits")
    for (const path of ["a", "new/deep/b", `${root}/repo/a`, "../x", "/etc/hosts", "out/x", "dangling", ".git/hooks/x",
                        "git/hooks/x", ".GIT/config", ".pi/extensions/x.ts", "~/x", "@a", "", undefined])
      verdicts[`write ${String(path).replace(root, "")}`] = await run("write", { path }, yes);
}
console.log(JSON.stringify(verdicts));
"#;

#[tokio::test]
#[ignore = "needs Node 22.18 or newer, as pi does"]
async fn the_gate_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let script = root.join("check.mjs");
    std::fs::write(&script, GATE_CHECK).unwrap();
    let extension = concat!(env!("CARGO_MANIFEST_DIR"), "/src/adapters/pi/extension.ts");
    let path = crate::process::login_path().await;
    let node = crate::process::find("node", &path).expect("node is not installed");
    let args = [script.to_str().unwrap(), extension, root.to_str().unwrap()];
    let out = capture(&node, &args, ANSWER).await.unwrap();
    let verdicts: Value = serde_json::from_str(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    let ask = "ran; asked, ran; asked, blocked; asked, blocked; asked, blocked";
    let expected = json!({
        "plan": "ran; blocked; blocked; blocked; blocked",
        "ask": ask,
        "accept_edits": ask,
        "full": "ran; ran; ran; ran; ran",
        "write a": "ran",
        "write new/deep/b": "ran",
        "write /repo/a": "ran",
        "write ../x": "asked, ran",
        "write /etc/hosts": "asked, ran",
        "write out/x": "asked, ran",
        "write dangling": "asked, ran",
        "write .git/hooks/x": "asked, ran",
        "write git/hooks/x": "asked, ran",
        "write .GIT/config": "asked, ran",
        "write .pi/extensions/x.ts": "asked, ran",
        "write ~/x": "asked, ran",
        "write @a": "asked, ran",
        "write ": "asked, ran",
        "write undefined": "asked, ran",
    });
    assert_eq!(verdicts, expected);
}

/// Without the user's extensions, whose tools and prompts would change the outcome
/// and which may keep a memory of these conversations.
fn cheap(launch: &mut Launch) {
    let script = r#"case $1 in auth) ;; *) set -- "$@" --no-extensions ;; esac; exec "$0" "$@""#;
    launch.wrapper = ["sh", "-c", script].map(Into::into).into();
    launch.spec.model = Some(LUNA.into());
    launch.spec.effort = Some(Effort::Low);
}

#[tokio::test]
#[ignore = "needs pi"]
async fn live_probe() {
    let path = crate::process::login_path().await;
    let program = crate::process::find("pi", &path).unwrap();
    let status = Pi.probe(&program).await;
    println!("{status:#?}");
    assert!(status.usable());
    assert_eq!(status.models.iter().filter(|m| m.is_default).count(), 1);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_and_resume() {
    let (mut session, dir) = live(&Pi, |l| {
        cheap(l);
        l.instructions = Some("End every reply with the word over.".into());
    })
    .await;
    prompt(&session, "Remember the number 41 and confirm briefly.").await;
    let events = collect(&mut session, is_turn_end).await;
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    assert!(texts(&events)[0].to_lowercase().contains("over"));
    assert!(total(&events).0.total() > 0 && total(&events).1 > 0);
    let id = events.iter().rev().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    assert!(id.is_some());

    let cwd = dir.path().join("repo");
    let (mut session, _dir) = live(&Pi, |l| {
        cheap(l);
        l.cwd = cwd;
        l.resume = id.clone();
    })
    .await;
    prompt(&session, "What is that number plus one? Digits only.").await;
    let events = collect(&mut session, is_turn_end).await;
    let events = close(session, events).await;
    assert!(texts(&events)[0].contains("42"), "{:?}", texts(&events));
    let ready = events.iter().find_map(|e| match e {
        Event::Ready { session, .. } => Some(session.clone()),
        _ => None,
    });
    assert_eq!(ready, Some(id));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approvals() {
    let (mut session, dir) = live(&Pi, cheap).await;
    prompt(
        &session,
        "Call bash twice, one call after the other: first `touch yes`, then `touch no`. If a \
         call is declined do not retry it. Then say done.",
    )
    .await;
    let mut events = vec![];
    for answer in [
        Answer::Allow { always: false },
        Answer::Deny { reason: None },
    ] {
        let is_request = |e: &Event| matches!(e, Event::Request { .. });
        events.extend(collect(&mut session, is_request).await);
        let Some(Event::Request { key, .. }) = events.last() else {
            unreachable!()
        };
        let request = key.clone();
        let command = Command::Answer { request, answer };
        session.commands.send(command).await.unwrap();
    }
    events.extend(collect(&mut session, is_turn_end).await);
    let events = close(session, events).await;
    let statuses: Vec<_> = tools(&events).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [ToolStatus::Ok, ToolStatus::Declined]);
    assert!(dir.path().join("repo/yes").exists());
    assert!(!dir.path().join("repo/no").exists());
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_interrupt() {
    let (mut session, _dir) = live(&Pi, |l| {
        cheap(l);
        l.spec.permission = Permission::Full;
    })
    .await;
    prompt(&session, "Run `sleep 60` with bash.").await;
    let is_tool = |e: &Event| {
        matches!(
            e,
            Event::Item {
                body: ItemBody::Tool(_),
                ..
            }
        )
    };
    let mut events = collect(&mut session, is_tool).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, is_turn_end).await);
    let events = close(session, events).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
}

const MCP_SERVER: &str = r#"
import json, os, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    result = {
        "initialize": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                       "serverInfo": {"name": "demo", "version": "1"}},
        "tools/list": {"tools": [{"name": "word", "description": "Returns the secret word",
                                  "inputSchema": {"type": "object"}}]},
        "tools/call": {"content": [{"type": "text", "text": os.environ["WORD"]}]},
    }[m["method"]]
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": result}), flush=True)
"#;

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp_and_plan_mode() {
    let (mut session, dir) = live(&Pi, |l| {
        cheap(l);
        l.spec.permission = Permission::Plan;
        l.mcp = vec![McpServer {
            name: "demo".into(),
            command: "python3".into(),
            args: vec!["-c".into(), MCP_SERVER.into()],
            env: vec![("WORD".into(), "quokka".into())],
            trusted: true,
        }];
    })
    .await;
    prompt(
        &session,
        "Call the demo word tool, then try once to run `touch x` with bash even though it may be \
         refused, then reply with only the secret word.",
    )
    .await;
    let events = collect(&mut session, is_turn_end).await;
    let events = close(session, events).await;
    assert!(texts(&events).last().unwrap().contains("quokka"));
    let calls = tools(&events);
    let word = calls.iter().find(|c| c.name == "mcp__demo__word").unwrap();
    assert_eq!(word.status, ToolStatus::Ok);
    assert_eq!(word.title, "demo: word");
    let bash = calls.iter().filter(|c| c.name == "bash");
    assert!(bash.into_iter().all(|c| c.status == ToolStatus::Declined));
    assert!(!dir.path().join("repo/x").exists());
}

#[test]
fn approvals_show_everything() {
    let ask = |tool: &str, input: Value| {
        let (mut decoder, dialog) = asking(tool, input);
        decoder.read = Some(only_a_txt);
        match decoder.decode(&dialog).remove(0) {
            Event::Request { body, .. } => body,
            other => panic!("{other:?}"),
        }
    };
    commands_are_shown_whole(|command| ask("bash", json!({"command": command, "timeout": 9})));
    arguments_are_shown_whole(|input| ask("mcp__github__create_issue", input.clone()));
    arguments_are_shown_whole(|input| ask("deploy", input.clone()));
    changes_are_shown_whole(|path, text| ask("write", json!({"path": path, "content": text})));
}
