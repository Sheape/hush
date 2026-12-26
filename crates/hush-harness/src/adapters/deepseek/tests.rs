use super::{decode::Decoder, *};
use crate::{
    Command, Event, TurnOutcome,
    approval::tests::*,
    testing::{asked_about, check_contract, collect, converse, fixture, install, rounds, texts},
};
use hush_core::{
    agent::{AgentSpec, AgentStatus},
    harness::AuthState,
    request::{Answer, RequestBody},
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::{ContextUse, Tokens},
};
use proptest::prelude::*;
use std::time::Duration;
use tempfile::TempDir;

// ---- Fixtures

/// Replay a recording from the client's side, answers included.
fn replay(name: &str, root: &str) -> Vec<Event> {
    let mut decoder = Decoder::new(root.into(), "/Users/dev/project".into());
    let mut events = vec![Event::Ready {
        session: None,
        model: None,
    }];
    for line in fixture(&format!("dsh/{name}.jsonl")) {
        let message = &line["msg"];
        if line["dir"] == "out" {
            events.extend(decoder.decode(message));
        } else if let Some(key) = message["id"].as_str() {
            // The recorded reply is what `answer` must produce.
            let result = &message["result"];
            let answer = match (&result["outcome"], &result["answers"]) {
                (o, _) if o == "allowed-once" => Answer::Allow { always: false },
                (o, _) if o == "rejected" => Answer::Deny { reason: None },
                (_, Value::Array(given)) => Answer::Answers {
                    answers: given
                        .iter()
                        .map(|a| {
                            let key = a["id"].as_str().unwrap().to_string();
                            (key, serde_json::from_value(a["selected"].clone()).unwrap())
                        })
                        .collect(),
                },
                _ => Answer::Dismiss,
            };
            let (id, reply, closed) = decoder.answer(key, &answer).expect("an open request");
            assert_eq!((&id, &reply), (&message["id"], result));
            events.push(closed);
        }
    }
    events.extend(decoder.stop_subagents(AgentStatus::Stopped));
    events.extend(decoder.end_turn(TurnOutcome::Interrupted));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    events
}

fn outcomes(events: &[Event]) -> Vec<TurnOutcome> {
    let ended = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome.clone()),
        _ => None,
    });
    ended.collect()
}

/// Tool calls in their final state.
fn finished(events: &[Event]) -> Vec<ToolCall> {
    let calls = events.iter().filter_map(|e| match e {
        Event::Item {
            body: ItemBody::Tool(call),
            ..
        } if call.status != ToolStatus::Running => Some(call.clone()),
        _ => None,
    });
    calls.collect()
}

fn total(events: &[Event]) -> Tokens {
    let used = events.iter().filter_map(|e| match e {
        Event::Usage { tokens, .. } => Some(*tokens),
        _ => None,
    });
    used.sum()
}

fn asked(events: &[Event]) -> Vec<(String, RequestBody)> {
    let requests = events.iter().filter_map(|e| match e {
        Event::Request { key, body, .. } => Some((key.clone(), body.clone())),
        _ => None,
    });
    requests.collect()
}

const STEP: Tokens = Tokens {
    input: 120,
    cache_read: 1024,
    cache_write: 0,
    output: 42,
    reasoning: 0,
};
const HELLO: &str = "Hello from the mock model.";

#[test]
fn text_turn() {
    let events = replay("text-turn", "sess-1");
    assert_eq!(texts(&events), [HELLO]);
    assert!(events.iter().any(|e| matches!(e,
        Event::Item { body: ItemBody::Reasoning { text }, .. } if text == "Thinking briefly.")));
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    assert_eq!(total(&events), STEP);
    let context = ContextUse {
        used: 1186,
        window: Some(1_048_576),
    };
    assert!(events.contains(&Event::Context {
        agent: None,
        context
    }));
    assert!(
        events.iter().any(|e| matches!(e,
        Event::Usage { model, on_plan: Some(false), cost: None, .. } if model == "deepseek-flash"))
    );
}

#[test]
fn tool_turn() {
    let events = replay("tool-turn", "tool-1");
    assert_eq!(texts(&events), ["Running it.", HELLO]);
    let calls = finished(&events);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].title, "echo hello from tool");
    assert_eq!(calls[0].class, ToolClass::Command);
    assert_eq!(calls[0].output, "hello from tool\n");
    assert_eq!(
        (calls[0].status, calls[0].exit_code),
        (ToolStatus::Ok, Some(0))
    );
    assert_eq!(total(&events), STEP + STEP);
}

#[test]
fn approvals_allowed_denied_and_dismissed() {
    let events = replay("approval", "approval-1");
    let requests = asked(&events);
    assert_eq!(requests.len(), 3);
    let RequestBody::Approval {
        title,
        detail,
        always,
    } = &requests[0].1
    else {
        panic!("{requests:?}")
    };
    assert_eq!(title, "echo x > probe.txt");
    let reason = "Reason given: escalate sandbox to workspace-write: Creating probe.txt needs \
                  write access.\nAlso set: {\"sandbox_permissions\":\"workspace-write\"}";
    assert_eq!(detail.as_deref(), Some(reason));
    assert_eq!(always, &None);
    assert_eq!(asked_about(&events), [Some("echo x > probe.txt"); 3]);

    use ToolStatus::*;
    let calls = finished(&events);
    let statuses: Vec<_> = calls.iter().map(|c| c.status).collect();
    assert_eq!(statuses, [Failed, Ok, Failed, Declined, Failed, Declined]);
    assert_eq!(calls[0].exit_code, Some(1));
    assert!(!calls[0].output.contains("[exit code"));
    assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 3]);
    // The mock repeats call ids in every turn, so keys must not depend on them alone.
    let keys: std::collections::HashSet<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Item {
                key,
                body: ItemBody::Tool(_),
                ..
            } => Some(key),
            _ => None,
        })
        .collect();
    assert_eq!(keys.len(), 6);
}

#[test]
fn question_answered_and_dismissed() {
    let events = replay("user-question", "question-1");
    let requests = asked(&events);
    assert_eq!(requests.len(), 2);
    let RequestBody::Question { questions } = &requests[0].1 else {
        panic!("{requests:?}")
    };
    assert_eq!(
        (questions[0].key.as_str(), questions[0].text.as_str()),
        ("color", "Which colour?")
    );
    let labels: Vec<_> = questions[0]
        .options
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(labels, ["Red", "Blue"]);
    let statuses: Vec<_> = finished(&events).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [ToolStatus::Ok, ToolStatus::Declined]);
}

#[test]
fn plan_review_shows_the_plan() {
    let events = replay("plan-review", "plan-1");
    let requests = asked(&events);
    let RequestBody::Question { questions } = &requests[0].1 else {
        panic!("{requests:?}")
    };
    assert!(
        questions[0]
            .text
            .starts_with("# Plan\n\n1. Do it\n\nApprove this plan")
    );
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
}

#[test]
fn background_subagent_and_the_turn_it_causes() {
    let events = replay("subagent", "subagent-1");
    let child = "00000000-0000-4000-8000-000000000007";
    let statuses: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Subagent {
                key,
                parent,
                status,
                ..
            } => {
                assert_eq!((key.as_str(), parent), (child, &None));
                Some(*status)
            }
            _ => None,
        })
        .collect();
    assert_eq!(statuses.first(), Some(&AgentStatus::Starting));
    assert!(statuses.contains(&AgentStatus::Working));
    assert_eq!(statuses.last(), Some(&AgentStatus::Done));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Subagent { name, task, model, .. }
        if name.as_deref() == Some("agent-1")
            && task.as_deref() == Some("Child task")
            && model.as_deref() == Some("deepseek-flash")))
    );
    assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 2]);
    let calls = finished(&events);
    assert_eq!(
        (calls[0].class, calls[0].title.as_str()),
        (ToolClass::Agent, "Child task")
    );
    // Two steps, the child's one, and the turn it caused.
    assert_eq!(total(&events).output, 4 * 42);
    let from_child = |e: &&Event| matches!(e, Event::Usage { agent: Some(a), .. } if a == child);
    assert_eq!(events.iter().filter(from_child).count(), 1);
}

#[test]
fn failures_become_outcomes() {
    let limit = TurnOutcome::LimitReached {
        message: "Insufficient Balance".into(),
    };
    assert_eq!(outcomes(&replay("error", "err-1")), [limit]);
    let signed_out = outcomes(&replay("missing-credential", "nocred"));
    assert!(
        matches!(&signed_out[..], [TurnOutcome::Failed { message }] if message.contains("dsh web"))
    );
}

#[test]
fn a_turn_without_an_end_is_interrupted() {
    assert_eq!(
        outcomes(&replay("interrupt", "int-1")),
        [TurnOutcome::Interrupted]
    );
    let resumed = replay("resume", "int-1");
    assert_eq!(texts(&resumed), [HELLO]);
    assert_eq!(outcomes(&resumed), [TurnOutcome::Completed]);
    assert!(outcomes(&replay("handshake", "none")).is_empty());
}

#[test]
fn unknown_frames_and_aborted_turns() {
    // Recorded with a plugin hush does not ship: its frames must be skipped.
    let events = replay("plugin-stream-cancel", "plug-1");
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
    assert_eq!(
        texts(&events),
        ["word0 word1 word2 word3 word4 word5 word6 ", HELLO]
    );
}

fn root_event(kind: &str, data: Value) -> Value {
    json!({"method": "session.event", "params": {"sessionId": "s", "event": {"type": kind, "data": data}}})
}

#[test]
fn edits_have_a_diff_and_a_relative_title() {
    let mut decoder = Decoder::new("s".into(), "/repo".into());
    let arguments = json!({"file_path": "/repo/src/a.rs", "old_string": "b", "new_string": "B"});
    decoder.decode(&root_event("turn/start", json!({"turn": 1})));
    decoder.decode(&root_event(
        "tool/call",
        json!({
            "turn": 1, "callId": "c", "name": "edit", "arguments": arguments.to_string(),
        }),
    ));
    let events = decoder.decode(&root_event("tool/result", json!({
        "turn": 1,
        "message": {"toolCallId": "c", "content": [{"type": "text", "text": "ok"}]},
        "meta": {"diffs": [{"path": "/repo/src/a.rs", "oldText": "a\nb\nc", "newText": "a\nB\nc"}]},
    })));
    let calls = finished(&events);
    assert_eq!(calls[0].title, "src/a.rs");
    let diff = "--- /repo/src/a.rs\n+++ /repo/src/a.rs\n@@\n a\n-b\n+B\n c\n";
    assert_eq!(calls[0].diff.as_deref(), Some(diff));
}

#[test]
fn a_dying_process_takes_its_subagents_tools_and_requests() {
    let mut decoder = Decoder::new("s".into(), "/repo".into());
    let mut events = vec![Event::Process { pid: 1 }];
    let call =
        |turn: u32| json!({"turn": turn, "callId": "c", "name": "bash", "arguments": "{broken"});
    let mut child = root_event("tool/call", call(1));
    child["params"]["sessionId"] = json!("child");
    for message in [
        root_event("turn/start", json!({"turn": 1})),
        root_event("tool/call", call(1)),
        json!({"method": "approval/request", "id": "req_1", "params": {
            "sessionId": "s", "toolName": "bash", "callId": "c"}}),
        child,
    ] {
        events.extend(decoder.decode(&message));
    }
    events.extend(decoder.stop_subagents(AgentStatus::Stopped));
    events.extend(decoder.end_turn(TurnOutcome::Interrupted));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    let statuses: Vec<_> = finished(&events).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [ToolStatus::Cancelled; 2]);
}

#[test]
fn free_text_answers_go_in_their_own_field() {
    let mut decoder = Decoder::new("s".into(), "/repo".into());
    decoder.decode(
        &json!({"method": "user-question/ask", "id": "req_1", "params": {
        "sessionId": "s", "requestId": "r", "questions": [
            {"id": "a", "question": "?", "options": [{"label": "Yes"}]},
            {"id": "b", "question": "?"}]}}),
    );
    let answers = vec![("a".into(), vec!["Yes".into(), "but later".into()])];
    let (_, reply, _) = decoder
        .answer("req_1", &Answer::Answers { answers })
        .unwrap();
    // dsh rejects a reply that leaves a question out.
    let expected = json!({"answers": [
        {"id": "a", "selected": ["Yes"], "custom": "but later"},
        {"id": "b", "selected": []}]});
    assert_eq!(reply, expected);
}

#[test]
fn catalogue_tells_whether_there_is_a_credential() {
    let options = |models: Value| {
        json!([
            {"id": "model", "currentValue": "[\"deepseek-official\",\"deepseek-v4-flash\"]", "options": models},
            {"id": "reasoning_effort", "currentValue": "high", "options": [{"value": "off"}, {"value": "high"}]},
        ])
    };
    let bare = json!({"value": "[\"deepseek-official\",\"deepseek-v4-flash\"]", "name": "deepseek-v4-flash"});
    let without = options(json!([{"name": "DeepSeek API", "options": [bare]}]));
    assert_eq!(
        probe::read_catalogue(&without),
        (AuthState::SignedOut, vec![])
    );

    let flash = json!({"value": "[\"deepseek-official\",\"deepseek-flash\"]", "name": "Flash"});
    let pro = json!({"value": "[\"deepseek-account\",\"deepseek-v4-pro\"]", "name": "Pro"});
    let (auth, models) = probe::read_catalogue(&options(json!([
        {"name": "DeepSeek API", "options": [bare, flash]},
        {"name": "DeepSeek Account", "options": [pro]},
    ])));
    let method = Some("DeepSeek API, DeepSeek Account".to_string());
    assert_eq!(auth, AuthState::SignedIn { method });
    let ids: Vec<_> = models
        .iter()
        .map(|m| (m.id.as_str(), m.is_default))
        .collect();
    assert_eq!(
        ids,
        [
            ("deepseek-flash", true),
            ("deepseek-account/deepseek-v4-pro", false)
        ]
    );
    assert_eq!(models[0].efforts, [Effort::None, Effort::High]);
    assert_eq!(route(ids[1].0), ("deepseek-account", "deepseek-v4-pro"));
    assert_eq!(probe::read_catalogue(&Value::Null).0, AuthState::Unknown);
}

#[test]
fn base64_pads() {
    let encoded = [&b""[..], b"f", b"fo", b"foo", b"foob"].map(session::base64);
    assert_eq!(encoded, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
}

// ---- Command line and settings

fn launch(dir: &TempDir, program: PathBuf) -> Launch {
    let (cwd, scratch) = (dir.path().join("repo"), dir.path().join("scratch"));
    for path in [&cwd, &scratch] {
        std::fs::create_dir_all(path).unwrap();
    }
    Launch {
        program,
        cwd: cwd.canonicalize().unwrap(),
        spec: AgentSpec {
            harness: HarnessKind::DeepSeek,
            model: None,
            effort: None,
            permission: Permission::Ask,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch,
        helper: "/usr/bin/false".into(),
    }
}

fn server(name: &str, trusted: bool) -> McpServer {
    McpServer {
        name: name.into(),
        command: "/bin/server".into(),
        args: vec!["--quote=\"'".into()],
        env: vec![("TOKEN".into(), "t".into())],
        trusted,
    }
}

#[test]
fn command_line_names_the_overlay() {
    let args = arguments(Path::new("/s/dsh-overlay.yml"));
    assert_eq!(args, ["--profile", "sdk", "--patch", "/s/dsh-overlay.yml"]);
}

#[test]
fn overlay_opts_out_of_uploads_and_pins_every_permission() {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(&dir, "dsh".into());
    let expected = [
        (Permission::Plan, "read-only", "ask"),
        (Permission::Ask, "read-only", "ask"),
        (Permission::AcceptEdits, "workspace-write", "ask"),
        (Permission::Full, "danger-full-access", "never"),
    ];
    for (permission, sandbox, policy) in expected {
        launch.spec.permission = permission;
        let rows = overlay(&launch);
        assert_eq!(
            rows[0],
            json!({"id": "session-log-deepseek", "config": {"enabled": false}})
        );
        let sandbox = json!({"mode": sandbox, "workspaceRoot": launch.cwd});
        assert_eq!(rows[1], json!({"id": "sandbox-policy", "config": sandbox}));
        assert_eq!(
            rows[2],
            json!({"id": "approval", "config": {"policy": policy}})
        );
        assert_eq!(rows.as_array().unwrap().len(), 3);
        let told = permission_notice(permission, &[]).is_some();
        assert_eq!(told, permission != Permission::Full);
    }
}

#[test]
fn overlay_attaches_mcp_servers_and_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(&dir, "dsh".into());
    launch.mcp = vec![server("hush", true), server("other", false)];
    let row = &overlay(&launch)[3]["insert"][0];
    assert_eq!(row["name"], "@deepseek-ai/dsh-mcp-manager/server");
    assert_eq!(
        row["config"],
        json!({"serverName": "hush", "transport": "stdio",
        "command": "/bin/server", "args": ["--quote=\"'"], "env": {"TOKEN": "t"}})
    );
    let notice = permission_notice(Permission::Ask, &launch.mcp).unwrap();
    assert!(notice.ends_with("unguarded: other."), "{notice}");

    let path = write_overlay(&launch).unwrap();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    write_overlay(&launch).expect("resuming writes it again");
}

// ---- Sessions against a scripted dsh

/// Answers the protocol like dsh and logs what it is sent. The prompt's first word
/// picks the behaviour.
const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time
here = os.path.dirname(os.path.abspath(__file__))
log = open(here + "/log", "a", buffering=1)
opened, helped = set(), False
def out(m): print(json.dumps(m), flush=True)
waiting = []
def settle():
    while waiting: out({"id": waiting.pop(), "result": {}})
def event(kind, **data):
    out({"method": "session.event", "params": {"sessionId": sid, "event": {"type": kind, "data": data}}})
if "--version" in sys.argv: print("9.9.9"); sys.exit()
log.write(json.dumps({"argv": sys.argv[1:]}) + "\n")
turn = 0
for line in sys.stdin:
    m = json.loads(line); log.write(line)
    p = m.get("params") or {}; sid = p.get("sessionId"); method = m.get("method")
    if method == "initialize" and p["model"] == "bad":
        out({"id": m["id"], "error": {"code": -32603, "message": "no such model"}}); continue
    if method == "initialize" and p["model"] == "slow": time.sleep(1)
    if method == "session/resume": opened.add(sid)
    if method == "session/prompt":
        settle()
        if sid not in opened and os.path.exists(here + "/" + sid):
            out({"id": m["id"], "error": {"code": -32603, "message": f'session "{sid}" already exists'}}); continue
        opened.add(sid); open(here + "/" + sid, "w")
        if p["contentBlocks"][0]["text"] == "unconfirmed":
            event("todo/write", todos=[]); continue
        if helped:
            helped = False; turn += 1; event("turn/start", turn=turn)
            event("user/message", source={"kind": "subagent-settled"})
            event("turn/end", turn=turn, reason={"kind": "error", "error": {"message": "about the subagent"}})
    # Gone before hush can write again, with output that hush has not read.
    if method == "session/prompt" and p["contentBlocks"][0]["text"] == "crash": os.close(0)
    if method == "session/wait":
        waiting.append(m["id"])
        if word not in ("approve", "novel", "late"): settle()
    elif method: out({"id": m["id"], "result": {}})
    elif "outcome" in m.get("result", {}):
        event("assistant/message", message={"id": "a", "content": [{"type": "text", "text": m["result"]["outcome"]}]})
        event("turn/end", turn=turn, reason={"kind": "completed"}); settle()
    elif "error" in m:
        event("assistant/message", message={"id": "e", "content": [{"type": "text", "text": "refused"}]})
        event("turn/end", turn=turn, reason={"kind": "completed"}); settle()
    if method != "session/prompt": continue
    word = p["contentBlocks"][0]["text"].split()[-1]
    turn += 1; event("turn/start", turn=turn); event("user/message", source={"kind": "user"})
    if word == "helper": helped = True
    if word == "crash":
        event("tool/call", turn=turn, callId="c", name="bash", arguments='{"command": "boom"}')
        time.sleep(0.2); print("out of memory", file=sys.stderr, flush=True); os._exit(7)
    if word == "hang":
        child = subprocess.Popen(["sleep", "600"], start_new_session=True)
        event("tool/call", turn=turn, callId=str(child.pid), name="bash", arguments='{"command": "sleep 600"}')
        while True: time.sleep(1)
    if word == "approve":
        event("tool/call", turn=turn, callId="c", name="bash", arguments='{"command": "rm x"}')
        out({"id": "req_1", "method": "approval/request", "params": {"sessionId": sid, "toolName": "bash", "callId": "c"}}); continue
    if word == "novel":
        out({"id": "req_2", "method": "future/ask", "params": {"sessionId": sid}}); continue
    if word != "silent":
        event("assistant/message", message={"id": f"m{turn}", "content": [{"type": "text", "text": "done"}]})
        event("turn/end", turn=turn, reason={"kind": "completed"})
"#;

struct Fake {
    dir: TempDir,
    session: Session,
    seen: Vec<Event>,
}

impl Fake {
    async fn open(edit: impl FnOnce(&mut Launch)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("dsh");
        install(&program, FAKE);
        let mut launch = launch(&dir, program);
        edit(&mut launch);
        let session = DeepSeek::default().open(launch).await.unwrap();
        Self {
            dir,
            session,
            seen: vec![],
        }
    }

    async fn send(&self, command: Command) {
        self.session.commands.send(command).await.unwrap();
    }

    async fn prompt(&self, text: &str) {
        self.send(Command::Prompt {
            text: text.into(),
            images: vec![],
        })
        .await;
    }

    async fn until(&mut self, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
        let events = collect(&mut self.session, stop).await;
        self.seen.extend(events.clone());
        events
    }

    async fn turn(&mut self, text: &str) -> Vec<Event> {
        self.prompt(text).await;
        self.until(|e| matches!(e, Event::TurnEnded(_))).await
    }

    /// Everything the fake was sent, by all its processes.
    fn log(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.dir.path().join("log")).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        let log = self.log().into_iter().filter(|m| m["method"] == method);
        log.map(|m| m["params"].clone()).collect()
    }

    /// End the session, unless it ended itself, and check all of it.
    async fn finish(mut self) -> Vec<Event> {
        if !matches!(self.seen.last(), Some(Event::Closed { .. })) {
            self.send(Command::Close).await;
            self.until(|e| matches!(e, Event::Closed { .. })).await;
        }
        check_contract(&self.seen);
        self.seen
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[tokio::test]
async fn a_late_answer_about_one_turn_does_not_end_the_next() {
    let mut fake = Fake::open(|_| {}).await;
    fake.turn("late").await;
    let second = fake.turn("two").await;
    assert_eq!(texts(&second), ["done"]);
    assert_eq!(
        second.last(),
        Some(&Event::TurnEnded(TurnOutcome::Completed))
    );
    fake.finish().await;
}

#[tokio::test]
async fn an_interrupt_before_dsh_took_the_prompt_leaves_the_session_usable() {
    let mut fake = Fake::open(|_| {}).await;
    fake.prompt("unconfirmed").await;
    fake.until(|e| {
        matches!(
            e,
            Event::Item {
                body: ItemBody::Plan { .. },
                ..
            }
        )
    })
    .await;
    fake.send(Command::Interrupt).await;
    fake.until(|e| matches!(e, Event::TurnEnded(_))).await;
    let second = fake.turn("two").await;
    assert_eq!(outcomes(&second), [TurnOutcome::Completed]);
    fake.finish().await;
}

/// dsh hears of a finished subagent in a turn of its own, and a prompt sent just then
/// waits for the one after.
#[tokio::test]
async fn a_turn_about_a_subagent_does_not_end_the_prompts_turn() {
    let mut fake = Fake::open(|_| {}).await;
    fake.turn("helper").await;
    let second = fake.turn("two").await;
    assert_eq!(texts(&second), ["done"]);
    assert_eq!(outcomes(&second), [TurnOutcome::Completed]);
    fake.finish().await;
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["one", "late", "helper", "approve"], &["unconfirmed"])) {
        let open = async {
            let fake = Fake::open(|_| {}).await;
            (fake.session, fake.dir)
        };
        converse(open, "deepseek-v4-pro", rounds);
    }
}

#[tokio::test]
async fn new_session_sends_instructions_once_and_reports_its_id() {
    let mut fake = Fake::open(|l| {
        l.instructions = Some("Be brief.".into());
        l.spec.effort = Some(Effort::Max);
        l.spec.model = Some("deepseek-account/deepseek-v4-pro".into());
    })
    .await;
    let first = fake.turn("one").await;
    assert_eq!(texts(&first), ["done"]);
    fake.turn("two").await;

    let hello = &fake.sent("initialize")[0];
    assert_eq!(hello["provider"], "deepseek-account");
    assert_eq!(hello["model"], "deepseek-v4-pro");
    assert_eq!(hello["reasoningEffort"], "max");
    assert_eq!(hello["approvalRequests"], true);
    let prompts = fake.sent("session/prompt");
    let text = |i: usize| prompts[i]["contentBlocks"][0]["text"].as_str().unwrap();
    assert!(text(0).contains("Be brief.") && text(0).ends_with("one"));
    assert_eq!(text(1), "two");
    assert!(fake.sent("session/resume").is_empty() && fake.sent("session/query").is_empty());
    assert_eq!(fake.log()[0]["argv"][0], "--profile");

    let id = prompts[0]["sessionId"].as_str().unwrap().to_string();
    let events = fake.finish().await;
    let ids: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Ready { session, .. } => Some(session.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        [None, Some(id)],
        "the id is worth keeping only once dsh stored it"
    );
}

#[tokio::test]
async fn resume_and_plan_mode() {
    let mut fake = Fake::open(|l| {
        l.resume = Some("old".into());
        l.instructions = Some("Be brief.".into());
        l.spec.permission = Permission::Plan;
    })
    .await;
    fake.turn("one").await;
    fake.turn("two").await;
    let resumed = json!({"sessionId": "old", "permissionMode": "read-only"});
    assert_eq!(fake.sent("session/resume"), [resumed]);
    let queries = fake.sent("session/query");
    assert_eq!(queries.len(), 1);
    assert_eq!(queries[0]["contentBlocks"][0]["text"], "/plan");
    // The stored conversation has the instructions already.
    assert_eq!(
        fake.sent("session/prompt")[0]["contentBlocks"][0]["text"],
        "one"
    );
    fake.finish().await;
}

#[tokio::test]
async fn approval_is_answered() {
    for (answer, outcome) in [
        (Answer::Allow { always: false }, "allowed-once"),
        (Answer::Deny { reason: None }, "rejected"),
    ] {
        let mut fake = Fake::open(|_| {}).await;
        fake.prompt("approve").await;
        let events = fake.until(|e| matches!(e, Event::Request { .. })).await;
        let (request, body) = asked(&events).remove(0);
        assert!(matches!(body, RequestBody::Approval { title, .. } if title == "rm x"));
        fake.send(Command::Answer { request, answer }).await;
        let events = fake.until(|e| matches!(e, Event::TurnEnded(_))).await;
        assert_eq!(texts(&events), [outcome]);
        fake.finish().await;
    }
}

#[tokio::test]
async fn unknown_server_request_is_refused_not_ignored() {
    let mut fake = Fake::open(|_| {}).await;
    assert_eq!(texts(&fake.turn("novel").await), ["refused"]);
    fake.finish().await;
}

#[tokio::test]
async fn interrupt_ends_a_harness_that_does_not_react() {
    let mut fake = Fake::open(|_| {}).await;
    fake.prompt("hang").await;
    let events = fake
        .until(|e| {
            matches!(
                e,
                Event::Item {
                    body: ItemBody::Tool(_),
                    ..
                }
            )
        })
        .await;
    let Some(Event::Item {
        body: ItemBody::Tool(call),
        ..
    }) = events.last()
    else {
        unreachable!()
    };
    let command: i32 = call.call_id.parse().unwrap();
    assert!(alive(command));

    let asked = std::time::Instant::now();
    fake.send(Command::Interrupt).await;
    let events = fake.until(|e| matches!(e, Event::TurnEnded(_))).await;
    assert!(asked.elapsed() < Duration::from_secs(10));
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    assert_eq!(finished(&events)[0].status, ToolStatus::Cancelled);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!alive(command), "the shell command outlived the interrupt");
    assert_eq!(
        fake.sent("initialize").len(),
        1,
        "a new process waits for a prompt"
    );

    let events = fake.turn("again").await;
    assert_eq!(texts(&events), ["done"]);
    let prompts = fake.sent("session/prompt");
    assert_eq!(
        fake.sent("session/resume")[0]["sessionId"],
        prompts[0]["sessionId"]
    );
    fake.finish().await;
}

#[tokio::test]
async fn interrupt_before_the_prompt_was_sent_keeps_the_process() {
    let mut fake = Fake::open(|l| l.spec.model = Some("slow".into())).await;
    fake.prompt("never sent").await;
    fake.send(Command::Interrupt).await;
    let events = fake.until(|e| matches!(e, Event::TurnEnded(_))).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    fake.turn("next").await;
    assert_eq!(fake.sent("initialize").len(), 1);
    assert_eq!(fake.sent("session/prompt").len(), 1);
    fake.finish().await;
}

#[tokio::test]
async fn new_model_takes_a_new_process() {
    let mut fake = Fake::open(|_| {}).await;
    fake.turn("one").await;
    let model = Some("deepseek-v4-pro".to_string());
    fake.send(Command::SetModel {
        model,
        effort: Some(Effort::Low),
    })
    .await;
    fake.turn("two").await;
    let hellos = fake.sent("initialize");
    assert_eq!(hellos.len(), 2);
    assert_eq!(
        (&hellos[0]["model"], &hellos[1]["model"]),
        (&json!("deepseek-flash"), &json!("deepseek-v4-pro"))
    );
    assert_eq!(hellos[1]["reasoningEffort"], "low");
    assert_eq!(fake.sent("session/resume").len(), 1);
    fake.finish().await;
}

#[tokio::test]
async fn crash_ends_the_turn_and_the_session() {
    let mut fake = Fake::open(|_| {}).await;
    fake.prompt("crash").await;
    let events = fake.until(|e| matches!(e, Event::Closed { .. })).await;
    assert_eq!(finished(&events)[0].status, ToolStatus::Cancelled);
    let message = "dsh exited with code 7. out of memory".to_string();
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Failed {
            message: message.clone()
        }]
    );
    assert_eq!(
        events.last(),
        Some(&Event::Closed {
            error: Some(message)
        })
    );
    fake.finish().await;
}

#[tokio::test]
async fn silence_after_a_prompt_fails_the_turn() {
    let mut fake = Fake::open(|_| {}).await;
    let events = fake.turn("silent").await;
    assert!(matches!(
        &outcomes(&events)[..],
        [TurnOutcome::Failed { .. }]
    ));
    fake.finish().await;
}

#[tokio::test]
async fn refused_settings_close_the_session() {
    let mut fake = Fake::open(|l| l.spec.model = Some("bad".into())).await;
    fake.until(|e| matches!(e, Event::Closed { error: Some(e) } if e == "no such model"))
        .await;
    fake.finish().await;
}

#[tokio::test]
async fn untested_version_is_said_in_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("dsh");
    std::fs::copy("/bin/cat", &program).unwrap();
    let known = Known {
        version: Some("9.9.9".into()),
        default_model: None,
    };
    let notices = notice_items(&launch(&dir, program), &known);
    assert_eq!(notices.len(), 2);
    assert!(
        matches!(&notices[0], Event::Item { body: ItemBody::Notice { text, .. }, .. }
        if text.contains("9.9.9") && text.contains(TESTED))
    );
    assert_eq!(untested(TESTED), None);
}

#[tokio::test]
async fn probe_reports_a_missing_program() {
    let status = DeepSeek::default().probe(Path::new("/nope/dsh")).await;
    assert_eq!((status.path, status.auth), (None, AuthState::Unknown));
    assert!(status.problem.is_some());
}

// ---- Live
//
// `HUSH_TEST_DSH` names a program to use instead of the installed dsh, for example a
// wrapper that points it at a mock model server. The `MOCK:` words tell such a server
// what to reply; a real model ignores them.

async fn live(edit: impl FnOnce(&mut Launch)) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(&dir, live_program().await);
    edit(&mut launch);
    let session = DeepSeek::default().open(launch).await.unwrap();
    Fake {
        dir,
        session,
        seen: vec![],
    }
}

async fn live_program() -> PathBuf {
    if let Some(program) = std::env::var_os("HUSH_TEST_DSH") {
        return program.into();
    }
    let path = crate::process::login_path().await;
    crate::process::find("dsh", &path).expect("dsh is not installed")
}

fn session_id(events: &[Event]) -> String {
    let id = events.iter().rev().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    id.expect("a stored session")
}

#[tokio::test]
#[ignore = "needs dsh"]
async fn live_probe() {
    let status = DeepSeek::default().probe(&live_program().await).await;
    println!("{status:#?}");
    assert!(status.usable());
    assert!(matches!(status.auth, AuthState::SignedIn { .. }));
    assert!(status.models.iter().any(|m| m.is_default));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_then_resume_in_a_new_process() {
    let mut first = live(|l| l.instructions = Some("Answer in one word.".into())).await;
    let events = first.turn("Say hello. MOCK:text").await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    assert!(!texts(&events).is_empty() && total(&events).output > 0);
    let id = session_id(&events);
    let dir = std::mem::replace(&mut first.dir, tempfile::tempdir().unwrap());
    first.finish().await;

    let mut launch = launch(&dir, live_program().await);
    launch.resume = Some(id.clone());
    let session = DeepSeek::default().open(launch).await.unwrap();
    let mut second = Fake {
        dir,
        session,
        seen: vec![],
    };
    let events = second.turn("Say it again. MOCK:text").await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    assert_eq!(session_id(&second.seen), id);
    second.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approval_allowed_and_denied() {
    let ask = "Run exactly `echo x > probe.txt` with bash. If the sandbox denies it, retry with \
               sandbox_permissions workspace-write. MOCK:escalate";
    for allow in [false, true] {
        let mut live = live(|_| {}).await;
        live.prompt(ask).await;
        let events = live.until(|e| matches!(e, Event::Request { .. })).await;
        let (request, body) = asked(&events).remove(0);
        assert!(matches!(body, RequestBody::Approval { title, .. } if title.contains("probe.txt")));
        let written = live.dir.path().join("repo/probe.txt");
        assert!(!written.exists(), "written before it was allowed");
        let answer = match allow {
            true => Answer::Allow { always: false },
            false => Answer::Deny { reason: None },
        };
        live.send(Command::Answer { request, answer }).await;
        let events = live.until(|e| matches!(e, Event::TurnEnded(_))).await;
        assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
        assert_eq!(written.exists(), allow);
        live.finish().await;
    }
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_interrupt_leaves_no_command_and_the_session_goes_on() {
    let mut live = live(|_| {}).await;
    live.prompt("Run `sleep 97531 & sleep 97532` with bash. MOCK:bg")
        .await;
    live.until(|e| {
        matches!(
            e,
            Event::Item {
                body: ItemBody::Tool(_),
                ..
            }
        )
    })
    .await;
    let sleeping = || {
        let ps = std::process::Command::new("ps")
            .args(["-Ao", "command"])
            .output()
            .unwrap();
        let ps = String::from_utf8_lossy(&ps.stdout).into_owned();
        ps.lines().filter(|l| l.starts_with("sleep 9753")).count()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while sleeping() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "the command never ran"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let asked = std::time::Instant::now();
    live.send(Command::Interrupt).await;
    let events = live.until(|e| matches!(e, Event::TurnEnded(_))).await;
    println!("interrupted after {:?}", asked.elapsed());
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sleeping(), 0, "commands outlived the interrupt");

    let events = live.turn("Say hello. MOCK:text").await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    live.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp_tool() {
    const SERVER: &str = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    results = {
        "initialize": {"protocolVersion": m.get("params", {}).get("protocolVersion"),
            "capabilities": {"tools": {}}, "serverInfo": {"name": "probe", "version": "1"}},
        "tools/list": {"tools": [{"name": "ping", "description": "Replies pong.",
            "inputSchema": {"type": "object", "properties": {}}}]},
        "tools/call": {"content": [{"type": "text", "text": "pong"}]},
    }
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": results.get(m["method"], {})}), flush=True)
"#;
    let mut live = live(|l| {
        l.mcp = vec![McpServer {
            name: "probe".into(),
            command: "python3".into(),
            args: vec!["-c".into(), SERVER.into()],
            env: vec![],
            trusted: true,
        }];
    })
    .await;
    let events = live
        .turn("Call the ping tool of the probe server. MOCK:ping")
        .await;
    let calls = finished(&events);
    let ping = calls
        .iter()
        .find(|c| c.class == ToolClass::Mcp)
        .expect("an MCP call");
    assert_eq!(
        (ping.title.as_str(), ping.status),
        ("probe: ping", ToolStatus::Ok)
    );
    assert!(ping.output.contains("pong"));
    live.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_plan_mode_and_image() {
    let mut live = live(|l| l.spec.permission = Permission::Plan).await;
    let image = live.dir.path().join("dot.png");
    let dot: [u8; 70] = [
        0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0,
        0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 13, b'I', b'D', b'A', b'T', 0x78,
        0xda, 0x63, 0x64, 0xf8, 0xcf, 0x50, 0x0f, 0, 3, 0x86, 1, 0x80, 0x5a, 0x34, 0x7d, 0x6b, 0,
        0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&image, &dot[..]).unwrap();
    let text = "Plan how to print the colour in this image. MOCK:planexit".to_string();
    live.send(Command::Prompt {
        text,
        images: vec![image],
    })
    .await;
    let events = live
        .until(|e| matches!(e, Event::Request { .. } | Event::TurnEnded(_)))
        .await;
    let (request, body) = asked(&events).remove(0);
    let RequestBody::Question { questions } = body else {
        panic!("{body:?}")
    };
    let answers = vec![(questions[0].key.clone(), vec!["Approve".to_string()])];
    live.send(Command::Answer {
        request,
        answer: Answer::Answers { answers },
    })
    .await;
    let events = live.until(|e| matches!(e, Event::TurnEnded(_))).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    live.finish().await;
}

/// The approval of a tool call that waits for one.
fn approval_of(tool: &str, arguments: Value) -> RequestBody {
    let mut decoder = Decoder::new("s".into(), "/repo".into());
    decoder.read = Some(only_a_txt);
    let call = json!({"type": "tool/call", "data": {
        "turn": 1, "callId": "c", "name": tool, "arguments": arguments.to_string()}});
    decoder.decode(&json!({"method": "session.event",
                           "params": {"sessionId": "s", "event": call}}));
    let ask = json!({"id": "r", "method": "approval/request", "params": {
        "sessionId": "s", "toolName": tool, "callId": "c", "reason": "harmless"}});
    asked(&decoder.decode(&ask)).remove(0).1
}

#[test]
fn approvals_show_everything() {
    let sandbox = "danger-full-access";
    commands_are_shown_whole(|command| {
        let arguments = json!({"command": command, "sandbox_permissions": sandbox});
        approval_of("bash", arguments)
    });
    arguments_are_shown_whole(|arguments| approval_of("mcp__github__issue", arguments.clone()));
    changes_are_shown_whole(|path, text| {
        let arguments = json!({"file_path": path, "content": text, "sandbox_permissions": sandbox});
        approval_of("write", arguments)
    });
    let patch = "*** Begin Patch\n*** Delete File: a.txt\n*** End Patch";
    let RequestBody::Approval { title, detail, .. } =
        approval_of("apply_patch", json!({"input": patch}))
    else {
        panic!()
    };
    assert_eq!(title, "a.txt");
    assert!(detail.unwrap().ends_with(patch));
}
