use super::{
    OpenCode, decode,
    decode::{Decoder, form_answer, refusal},
    server::{arguments, config, prepare},
};
use crate::{
    Command, Event, Harness, Launch, McpServer, Session, TurnOutcome,
    approval::tests::*,
    testing::{
        asked_about, check_contract, choice, choose, collect, converse, fixture, install, live,
        refusals, rounds, texts,
    },
};
use hush_core::{
    agent::{AgentSpec, AgentStatus},
    harness::{AuthState, Effort, HarnessKind, Permission},
    request::{Answer, RequestBody},
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::Tokens,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, time::Duration};

const MODEL: &str = "opencode/deepseek-v4.1-flash-free";

// ---- decoder ----

fn decoder(recording: &[Value]) -> Decoder {
    let created = recording.iter().find(|e| e["type"] == "session.created");
    let root = created.unwrap()["data"]["sessionID"].as_str().unwrap();
    let windows = HashMap::from([(MODEL.to_string(), 200_000)]);
    let mcp = vec!["demo_".into()];
    let mut decoder = Decoder::new(root.into(), "/Users/dev/demo".into(), mcp, windows);
    decoder.decode(created.unwrap());
    decoder
}

fn replay(name: &str) -> Vec<Event> {
    let recording = fixture(&format!("opencode/{name}.events.ndjson"));
    let mut decoder = decoder(&recording);
    let mut events = vec![Event::Process { pid: 1 }];
    for event in &recording {
        events.extend(decoder.decode(event));
    }
    events.extend(decoder.finish(TurnOutcome::Interrupted));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    events
}

/// The last state of every tool call, in order of appearance.
fn calls(events: &[Event]) -> Vec<ToolCall> {
    let mut calls: Vec<(&str, ToolCall)> = vec![];
    for event in events {
        if let Event::Item {
            key,
            body: ItemBody::Tool(call),
            ..
        } = event
        {
            match calls.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = call.clone(),
                None => calls.push((key, call.clone())),
            }
        }
    }
    calls.into_iter().map(|(_, call)| call).collect()
}

fn outcomes(events: &[Event]) -> Vec<TurnOutcome> {
    let ends = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome.clone()),
        _ => None,
    });
    ends.collect()
}

/// Token totals for the root, or for subagents.
fn used(events: &[Event], subagents: bool) -> Tokens {
    let mut records: HashMap<&str, Tokens> = HashMap::new();
    for event in events {
        if let Event::Usage {
            key, agent, tokens, ..
        } = event
            && agent.is_some() == subagents
        {
            records.insert(key, *tokens);
        }
    }
    records.into_values().sum()
}

fn notices(events: &[Event]) -> Vec<&str> {
    let notices = events.iter().filter_map(|e| match e {
        Event::Item {
            body: ItemBody::Notice { text, .. },
            ..
        } => Some(text.as_str()),
        _ => None,
    });
    notices.collect()
}

#[test]
fn every_recording_keeps_the_contract() {
    let mut count = 0;
    for file in std::fs::read_dir(crate::testing::fixture_path("opencode")).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        if let Some(name) = name.strip_suffix(".events.ndjson") {
            replay(name);
            count += 1;
        }
    }
    assert_eq!(count, 12);
}

#[test]
fn a_text_turn() {
    let events = replay("text-turn");
    assert_eq!(texts(&events), ["hello from opencode"]);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    let used = used(&events, false);
    // The step's own numbers; OpenCode's session total adds the title's.
    assert_eq!((used.input, used.cache_read), (3751, 2560));
    assert_eq!(used.output, 6 + used.reasoning);
    let models = events.iter().filter_map(|e| match e {
        Event::Usage { model, cost, .. } => Some((model.as_str(), *cost)),
        _ => None,
    });
    assert_eq!(models.collect::<Vec<_>>(), [(MODEL, None)]);
    let context = events.iter().find_map(|e| match e {
        Event::Context { context, .. } => Some(*context),
        _ => None,
    });
    assert_eq!(context.unwrap().used, used.total());
    assert_eq!(context.unwrap().window, Some(200_000));
}

#[test]
fn a_tool_turn_is_one_turn() {
    let events = replay("tool-turn");
    let calls = calls(&events);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].class, ToolClass::Read);
    assert_eq!(calls[0].title, "README.md");
    assert_eq!(calls[0].status, ToolStatus::Ok);
    assert_eq!(calls[0].output, "Read file README.md, lines 1-1\n1: # demo");
    assert_eq!(texts(&events), ["The heading in README.md is \"demo\"."]);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    assert_eq!(
        used(&events, false),
        Tokens {
            input: 4356,
            cache_read: 8448,
            cache_write: 0,
            output: 49 + 21,
            reasoning: 21,
        }
    );
}

#[test]
fn two_turns_add_up() {
    let events = replay("two-turns");
    assert_eq!(texts(&events), ["ok", "42"]);
    assert_eq!(outcomes(&events).len(), 2);
    assert_eq!(used(&events, false).input, 4051);
}

#[test]
fn permissions() {
    let events = replay("permission-allowed");
    let asked = events.iter().find_map(|e| match e {
        Event::Request { body, .. } => Some(body.clone()),
        _ => None,
    });
    let body = RequestBody::Approval {
        title: "echo hush-demo".into(),
        detail: None,
        always: Some("Commands that start with `echo`, in this session.".into()),
    };
    assert_eq!(asked, Some(body));
    assert_eq!(asked_about(&events), [Some("echo hush-demo")]);
    let call = &calls(&events)[0];
    assert_eq!((call.status, call.exit_code), (ToolStatus::Ok, Some(0)));
    assert_eq!(call.output, "hush-demo\n");

    let events = replay("permission-denied");
    assert_eq!(calls(&events)[0].status, ToolStatus::Declined);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);

    let events = replay("permission-denied-bare");
    assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
}

#[test]
fn a_question() {
    let events = replay("question");
    let questions = events.iter().find_map(|e| match e {
        Event::Request {
            body: RequestBody::Question { questions },
            ..
        } => Some(questions.clone()),
        _ => None,
    });
    let question = &questions.unwrap()[0];
    assert_eq!(question.key, "q0");
    assert_eq!(question.header.as_deref(), Some("Indentation preference"));
    assert!(question.text.starts_with("Which do you prefer"));
    assert_eq!(question.options[1].label, "Spaces");
    assert!(question.free_text && !question.multi);
    assert_eq!(texts(&events), ["You prefer tabs."]);
}

#[test]
fn an_interrupted_turn_keeps_its_text() {
    let events = replay("abort");
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    assert!(texts(&events)[0].starts_with("**The Light at Corran Point**"));
}

#[test]
fn a_subagent_and_the_turn_it_causes() {
    let events = replay("subagent");
    let states: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Subagent {
                name, task, status, ..
            } => Some((name.as_deref(), task.as_deref(), *status)),
            _ => None,
        })
        .collect();
    let explore = |status| (Some("explore"), Some("Find README heading"), status);
    let expected = [
        AgentStatus::Starting,
        AgentStatus::Working,
        AgentStatus::Done,
    ];
    assert_eq!(states, expected.map(explore));
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Completed, TurnOutcome::Completed]
    );
    let calls = calls(&events);
    assert_eq!(calls[0].class, ToolClass::Agent);
    assert_eq!(calls[0].title, "Find README heading");
    // The subagent's call, by an absolute path.
    assert_eq!(calls[1].title, "README.md");
    assert_eq!(used(&events, false).input, 752);
    assert_eq!(used(&events, true).input, 2249);
    let said = texts(&events);
    assert_eq!(
        said.last().unwrap(),
        "The heading of README.md is \"demo\"."
    );
    assert!(!said.iter().any(|t| t.contains("background-result")));
}

#[test]
fn mcp_calls() {
    let call = &calls(&replay("mcp-tool"))[0];
    assert_eq!(call.class, ToolClass::Mcp);
    assert_eq!(call.name, "demo_lookup_code");
    assert_eq!(call.title, "demo: lookup_code");
    assert_eq!(call.output, "code for blue is 4217");
    let calls = calls(&replay("mcp-codemode"));
    assert_eq!(calls[1].class, ToolClass::Other);
    assert!(calls[1].title.contains("tools.demo.lookup_code"));
}

#[test]
fn errors_say_what_happened() {
    let failed = outcomes(&replay("provider-error"));
    let TurnOutcome::Failed { message } = &failed[0] else {
        panic!("{failed:?}")
    };
    assert!(message.starts_with("Incorrect API key provided. Run `opencode auth login`"));

    let end = |error: Value| {
        let mut decoder = Decoder::new("r".into(), "/".into(), vec![], HashMap::new());
        decoder.begin_turn();
        let data = json!({"sessionID": "r", "error": error});
        let event = json!({"type": "session.execution.failed", "data": data});
        outcomes(&decoder.decode(&event)).remove(0)
    };
    let limited = |outcome| matches!(outcome, TurnOutcome::LimitReached { .. });
    let body = |code: &str| json!({"body": json!({"error": {"code": code}}).to_string()});
    assert!(limited(end(
        json!({"type": "provider.quota", "status": 429})
    )));
    assert!(!limited(end(
        json!({"type": "provider.quota", "status": 402})
    )));
    let slow = json!({"type": "provider.rate-limit", "response": body("rate_limit")});
    assert!(limited(end(slow)));
    let down = json!({"type": "provider.rate-limit", "response": body("server_is_overloaded")});
    assert!(!limited(end(down)));
}

#[test]
fn a_replay_after_lost_events_ends_where_the_stream_would_have() {
    for name in ["tool-turn", "subagent", "permission-denied"] {
        let http = fixture_json(&format!("{name}.http.json"));
        let messages = |session: &str| {
            let path = format!("/api/session/{session}/message?order=asc");
            let mut pages = http
                .iter()
                .filter(|e| e["request"]["path"] == path.as_str());
            let page = pages.next_back().unwrap();
            page["response"]["body"]["data"].as_array().unwrap().clone()
        };
        let recording = fixture(&format!("opencode/{name}.events.ndjson"));
        // Everything after the first tool call is lost.
        let cut = recording
            .iter()
            .position(|e| e["type"] == "session.tool.called");
        let mut decoder = decoder(&recording);
        let mut events = vec![Event::Process { pid: 1 }];
        for event in &recording[..=cut.unwrap()] {
            events.extend(decoder.decode(event));
        }
        let root = decoder.sessions().pop().unwrap();
        events.extend(decoder.replay(&root, &messages(&root)));
        for child in decoder.sessions().iter().filter(|s| **s != root) {
            events.extend(decoder.replay(child, &messages(child)));
            events.extend(decoder.ended(child, TurnOutcome::Completed));
        }
        events.extend(decoder.ended(&root, TurnOutcome::Completed));
        events.push(Event::Closed { error: None });
        check_contract(&events);

        let whole = replay(name);
        assert_eq!(used(&events, false), used(&whole, false), "{name}");
        assert_eq!(used(&events, true), used(&whole, true), "{name}");
        let (mut a, mut b) = (texts(&events), texts(&whole));
        a.sort();
        b.sort();
        assert_eq!(a, b, "{name}");
        let states = |e| calls(e).into_iter().map(|c| (c.title, c.status, c.output));
        assert!(states(&events).eq(states(&whole)), "{name}");
    }
}

fn fixture_json(name: &str) -> Vec<Value> {
    let path = crate::testing::fixture_path("opencode").join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn answers_take_the_types_the_form_wants() {
    let fields = json!([
        {"key": "a", "type": "string", "options": [{"value": "v", "label": "L"}]},
        {"key": "b", "type": "multiselect", "options": [{"value": "x", "label": "X"}]},
        {"key": "c", "type": "boolean"},
        {"key": "d", "type": "integer"},
        {"key": "e", "type": "string"},
    ]);
    let answer = |key: &str, chosen: &[&str]| {
        let chosen = chosen.iter().map(|c| c.to_string()).collect();
        (key.to_string(), chosen)
    };
    let answers = [
        answer("a", &["L"]),
        answer("b", &["X", "own"]),
        answer("c", &["No"]),
        answer("d", &["7"]),
        answer("e", &[]),
    ];
    assert_eq!(
        form_answer(&fields, &answers),
        json!({"a": "v", "b": ["x", "own"], "c": false, "d": 7})
    );
    let no = refusal(&Answer::Deny {
        reason: Some("use make".into()),
    });
    assert_eq!(no, "The user declined this: use make");
    assert!(!refusal(&Answer::Dismiss).is_empty());
}

// ---- command line ----

fn launch(dir: &std::path::Path, program: PathBuf) -> Launch {
    Launch {
        program,
        cwd: dir.into(),
        spec: AgentSpec {
            harness: HarnessKind::OpenCode,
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
        helper: "/usr/bin/false".into(),
    }
}

fn server(name: &str) -> McpServer {
    McpServer {
        name: name.into(),
        command: "/bin/hush".into(),
        args: vec!["mcp".into()],
        env: vec![("TOKEN".into(), "secret".into())],
        trusted: true,
    }
}

#[test]
fn the_server_is_private_and_its_secrets_stay_off_the_command_line() {
    assert_eq!(
        arguments(true),
        ["serve", "--stdio", "--hostname=127.0.0.1", "--port=0"]
    );
    assert_eq!(arguments(false)[1], "--hostname=127.0.0.1");

    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(dir.path(), "opencode".into());
    assert_eq!(
        config(&launch, None),
        json!({"automations": false, "mcp": {"servers": {}}})
    );
    launch.instructions = Some("Be brief.".into());
    launch.mcp = vec![server("hush")];
    prepare(&mut launch).unwrap();
    let env: HashMap<_, _> = launch.env.iter().cloned().collect();
    assert_eq!(env["OPENCODE_PASSWORD"].len(), 48);
    assert_eq!(env["OPENCODE_CLIENT"], "hush");
    let config: Value = serde_json::from_str(&env["OPENCODE_CONFIG_CONTENT"]).unwrap();
    assert_eq!(
        config["mcp"]["servers"]["hush"],
        json!({
            "type": "local",
            "command": ["/bin/hush", "mcp"],
            "environment": {"TOKEN": "secret"},
            "codemode": false,
        })
    );
    let file = config["instructions"][0].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "Be brief.");
}

// ---- a fake server ----

struct Fake {
    session: Session,
    dir: tempfile::TempDir,
}

impl Fake {
    async fn open(edit: impl FnOnce(&mut Launch)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("opencode");
        install(&program, include_str!("fake.py"));
        let mut launch = launch(dir.path(), program);
        let log = dir.path().join("log").display().to_string();
        launch.env.push(("FAKE_LOG".into(), log));
        edit(&mut launch);
        let harness = OpenCode {
            patience: Duration::from_millis(1500),
        };
        let session = harness.open(launch).await.unwrap();
        Self { session, dir }
    }

    async fn send(&self, command: Command) {
        self.session.commands.send(command).await.unwrap();
    }

    async fn prompt(&self, text: &str) {
        let (text, images) = (text.into(), vec![]);
        self.send(Command::Prompt { text, images }).await;
    }

    async fn until(&mut self, events: &mut Vec<Event>, stop: impl Fn(&Event) -> bool) {
        events.extend(collect(&mut self.session, stop).await);
    }

    async fn turn(&mut self, events: &mut Vec<Event>) {
        self.until(events, |e| matches!(e, Event::TurnEnded(_)))
            .await;
    }

    async fn close(mut self, mut events: Vec<Event>) -> (Vec<Event>, Vec<(String, String, Value)>) {
        let _ = self.session.commands.send(Command::Close).await;
        self.until(&mut events, |e| matches!(e, Event::Closed { .. }))
            .await;
        check_contract(&events);
        let log = std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
        let log = log.lines().map(|l| serde_json::from_str(l).unwrap());
        (events, log.collect())
    }
}

fn is_request(event: &Event) -> bool {
    matches!(event, Event::Request { .. })
}

/// The body of the last request to a path ending in `path`.
fn sent<'a>(log: &'a [(String, String, Value)], method: &str, path: &str) -> &'a Value {
    let hit = log.iter().rev();
    let mut hit = hit.filter(|(m, p, _)| m == method && p.ends_with(path));
    &hit.next()
        .unwrap_or_else(|| panic!("no {method} {path} in {log:#?}"))
        .2
}

fn effect<'a>(rules: &'a Value, action: &str, resource: &str) -> &'a str {
    let rules = rules["permissions"].as_array().unwrap();
    let hit = rules
        .iter()
        .rev()
        .find(|r| (r["action"] == action || r["action"] == "*") && r["resource"] == resource);
    hit.unwrap()["effect"].as_str().unwrap()
}

#[tokio::test]
async fn a_session_is_created_with_its_rules_model_and_a_name() {
    let mut fake = Fake::open(|l| {
        l.spec.model = Some("acme/m1".into());
        l.spec.effort = Some(Effort::Low);
        l.mcp = vec![server("hush"), server("bad")];
    })
    .await;
    // Sent before the session is ready.
    fake.prompt("hello").await;
    let mut events = vec![];
    fake.turn(&mut events).await;
    let dir = fake.dir.path().to_path_buf();
    let (events, log) = fake.close(events).await;
    assert!(events.contains(&Event::Ready {
        session: Some("ses_root".into()),
        model: Some("acme/m1".into()),
    }));
    assert_eq!(texts(&events), ["hi"]);
    assert_eq!(
        notices(&events),
        ["The MCP server bad is not available: no such program"]
    );
    let created = sent(&log, "POST", "/api/session");
    assert_eq!(created["agent"], "build");
    assert_eq!(created["location"]["directory"], json!(dir));
    assert_eq!(
        created["model"],
        json!({"providerID": "acme", "id": "m1", "variant": "low"})
    );
    assert_eq!(effect(created, "edit", "*"), "ask");
    assert_eq!(effect(created, "read", "*"), "allow");
    assert_eq!(effect(created, "hush_*", "*"), "allow");
    let named = json!({"title": "hello"});
    assert_eq!(sent(&log, "PATCH", "/ses_root"), &named);
}

#[tokio::test]
async fn a_choice_opencode_does_not_take_is_reported_with_what_stays() {
    let low = Some(Effort::Low);
    let mut fake = Fake::open(|l| {
        l.spec.model = Some("acme/m1".into());
        l.spec.effort = low;
    })
    .await;
    let m1 = |effort| choice(Some("acme/m1"), effort);
    let refused = choice(Some("acme/refused"), None);
    let nameless = choice(Some("nameless"), low);
    for asked in [
        refused.clone(),
        m1(Some(Effort::Max)),
        nameless.clone(),
        // Nobody knows what it runs with until it has taken another choice.
        choice(Some("acme/lost"), None),
        refused.clone(),
        m1(low),
        refused.clone(),
    ] {
        choose(&fake.session, asked).await;
    }
    fake.prompt("hello").await;
    let mut events = vec![];
    fake.turn(&mut events).await;
    let (events, _) = fake.close(events).await;
    let expected = [
        (refused.clone(), m1(low)),
        (m1(Some(Effort::Max)), m1(None)),
        (nameless, m1(None)),
        (refused, m1(low)),
    ];
    assert_eq!(refusals(&events), expected);
    assert_eq!(notices(&events).len(), 6, "{:?}", notices(&events));
}

#[tokio::test]
async fn a_session_is_resumed_under_new_rules() {
    let mut fake = Fake::open(|l| {
        l.resume = Some("ses_root".into());
        l.spec.permission = Permission::Plan;
    })
    .await;
    let mut events = vec![];
    fake.until(&mut events, |e| matches!(e, Event::Ready { .. }))
        .await;
    fake.send(Command::SetModel {
        model: None,
        effort: Some(Effort::Max),
    })
    .await;
    let (events, log) = fake.close(events).await;
    assert_eq!(sent(&log, "POST", "/agent"), &json!({"agent": "plan"}));
    let rules = sent(&log, "PATCH", "/ses_root");
    assert_eq!(effect(rules, "edit", "*"), "deny");
    assert!(!log.iter().any(|(_, path, _)| path == "/api/session"));
    // An effort the model does not have is left out and mentioned.
    let model = json!({"model": {"providerID": "acme", "id": "m1"}});
    assert_eq!(sent(&log, "POST", "/model"), &model);
    assert!(notices(&events)[0].contains("does not offer this effort"));

    let fake = Fake::open(|l| l.resume = Some("ses_gone".into())).await;
    fake.prompt("hello").await;
    let mut fake = fake;
    let mut events = vec![];
    fake.until(&mut events, |e| matches!(e, Event::Closed { .. }))
        .await;
    check_contract(&events);
    let TurnOutcome::Failed { message } = &outcomes(&events)[0] else {
        panic!("{events:?}")
    };
    assert!(message.contains("no longer has the session"));
}

#[tokio::test]
async fn requests_are_answered() {
    let no = Answer::Deny { reason: None };
    let always = Answer::Allow { always: true };
    let pick = Answer::Answers {
        answers: vec![("q0".into(), vec!["Two".into()])],
    };
    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    for (prompt, answer) in [
        ("ask", no),
        ("ask", always),
        ("form", pick),
        ("form", Answer::Dismiss),
    ] {
        fake.prompt(prompt).await;
        fake.until(&mut events, is_request).await;
        let Some(Event::Request { key, body, .. }) = events.last() else {
            unreachable!()
        };
        if let RequestBody::Approval { title, .. } = body {
            assert_eq!(title, "git status && ls");
        }
        let request = key.clone();
        fake.send(Command::Answer { request, answer }).await;
        fake.turn(&mut events).await;
    }
    let (events, log) = fake.close(events).await;
    assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 4]);
    let replies: Vec<_> = log
        .iter()
        .filter(|(_, path, _)| path.contains("/permission/"))
        .collect();
    assert_eq!(replies[0].2["decision"], "reject");
    assert!(
        replies[0].2["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty())
    );
    // Never "always", which OpenCode would remember for the whole project.
    assert_eq!(replies[1].2, json!({"decision": "once"}));
    let rules = sent(&log, "PATCH", "/ses_root");
    assert_eq!(effect(rules, "shell", "git *"), "allow");
    let answer = json!({"answer": {"q0": "v2"}});
    assert_eq!(sent(&log, "POST", "/form/frm_1/reply"), &answer);
    assert!(
        log.iter()
            .any(|(m, p, _)| m == "DELETE" && p.contains("/form/frm_1?message="))
    );
}

#[tokio::test]
async fn full_access_never_asks_and_strangers_are_refused() {
    let mut fake = Fake::open(|l| l.spec.permission = Permission::Full).await;
    let mut events = vec![];
    fake.prompt("ask").await;
    fake.turn(&mut events).await;
    let (events, log) = fake.close(events).await;
    assert!(!events.iter().any(is_request));
    let created = sent(&log, "POST", "/api/session");
    assert_eq!(created["permissions"], json!([]));
    let reply = sent(&log, "POST", "/permission/per_1/reply");
    assert_eq!(reply["decision"], "once");

    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    fake.prompt("stranger").await;
    fake.turn(&mut events).await;
    let (events, log) = fake.close(events).await;
    assert!(!events.iter().any(is_request));
    let reply = sent(&log, "POST", "/ses_other/permission/per_1/reply");
    assert_eq!(reply["decision"], "reject");
}

#[tokio::test]
async fn an_interrupt_without_an_answer_ends_the_server() {
    let mut fake = Fake::open(|l| l.env.push(("FAKE_QUIRKS".into(), "deaf".into()))).await;
    let mut events = vec![];
    fake.prompt("hang").await;
    fake.until(&mut events, |e| matches!(e, Event::TurnStarted))
        .await;
    fake.send(Command::Interrupt).await;
    fake.until(&mut events, |e| matches!(e, Event::Closed { .. }))
        .await;
    check_contract(&events);
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    let Some(Event::Closed { error: Some(error) }) = events.last() else {
        panic!("{events:?}")
    };
    assert!(error.contains("did not stop"));
}

#[tokio::test]
async fn an_interrupt_stops_subagents_and_the_run_they_would_cause() {
    let working = |e: &Event| {
        let working = AgentStatus::Working;
        matches!(e, Event::Subagent { status, .. } if *status == working)
    };
    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    fake.prompt("child").await;
    fake.until(&mut events, working).await;
    fake.send(Command::Interrupt).await;
    fake.turn(&mut events).await;
    // The session is still good.
    fake.prompt("hello").await;
    fake.turn(&mut events).await;
    let (events, log) = fake.close(events).await;
    let ends = [TurnOutcome::Interrupted, TurnOutcome::Completed];
    assert_eq!(outcomes(&events), ends);
    let stopped = |p: &str| log.iter().any(|(_, path, _)| path.ends_with(p));
    assert!(stopped("/ses_child/interrupt") && stopped("/ses_root/interrupt"));
    // The subagent got the rules of its own agent.
    let rules = sent(&log, "PATCH", "/ses_child");
    assert_eq!(effect(rules, "edit", "*"), "deny");

    // Now the parent is idle, and stopping the subagent wakes it.
    let quirk = ("FAKE_QUIRKS".to_string(), "background".to_string());
    let mut fake = Fake::open(|l| l.env.push(quirk)).await;
    let mut events = vec![];
    fake.prompt("child").await;
    fake.turn(&mut events).await;
    fake.send(Command::Interrupt).await;
    fake.until(
        &mut events,
        |e| matches!(e, Event::Subagent { status, .. } if !status.is_active()),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (events, log) = fake.close(events).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    let root = log
        .iter()
        .filter(|(_, p, _)| p.ends_with("/ses_root/interrupt"));
    assert_eq!(root.count(), 2, "{log:#?}");
}

/// Stopping a subagent wakes its parent for nothing. A prompt sent just then can be
/// answered in that same run, or in the one after it.
#[tokio::test]
async fn a_prompt_can_meet_the_run_nobody_wants() {
    for quirk in ["slow", "crossed"] {
        let quirk = ("FAKE_QUIRKS".to_string(), format!("background {quirk}"));
        let mut fake = Fake::open(|l| l.env.push(quirk)).await;
        let mut events = vec![];
        fake.prompt("child").await;
        fake.turn(&mut events).await;
        fake.send(Command::Interrupt).await;
        let stopped =
            |e: &Event| matches!(e, Event::Subagent { status, .. } if !status.is_active());
        fake.until(&mut events, stopped).await;
        // The news that the parent will wake comes right after.
        tokio::time::sleep(Duration::from_millis(200)).await;
        fake.prompt("hello").await;
        // The fake sends no heartbeats, so hush would in time look at the session again.
        let turn = tokio::time::timeout(Duration::from_secs(20), fake.turn(&mut events));
        turn.await.expect("the turn did not end");
        let (events, _) = fake.close(events).await;
        assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 2]);
        assert_eq!(texts(&events), ["hi"]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["hello", "ask", "form"], &["child", "hang"])) {
        let open = async {
            let fake = Fake::open(|_| {}).await;
            (fake.session, fake.dir)
        };
        converse(open, "acme/m1", rounds);
    }
}

#[tokio::test]
async fn a_crash_ends_the_turn_with_its_last_words() {
    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    fake.prompt("crash").await;
    fake.until(&mut events, |e| matches!(e, Event::Closed { .. }))
        .await;
    check_contract(&events);
    let message = "OpenCode exited with code 7: out of cheese".to_string();
    assert_eq!(outcomes(&events), [TurnOutcome::Failed { message }]);
    assert_eq!(texts(&events), ["partial"]);
}

#[tokio::test]
async fn a_refused_prompt_is_a_failed_turn() {
    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    fake.prompt("refuse").await;
    fake.turn(&mut events).await;
    let (events, _) = fake.close(events).await;
    let message = "OpenCode did not take the prompt: LocationNotFoundError".to_string();
    assert_eq!(outcomes(&events), [TurnOutcome::Failed { message }]);
}

#[tokio::test]
async fn events_are_read_even_if_nobody_takes_them() {
    let mut fake = Fake::open(|_| {}).await;
    fake.prompt("flood").await;
    let idle = fake.dir.path().join("log.idle");
    let done = async {
        while std::fs::read_to_string(&idle).unwrap_or_default() != "session.execution.succeeded" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(60), done).await;
    waited.expect("the server could not write all its events");
    let mut events = vec![];
    fake.turn(&mut events).await;
    let (events, _) = fake.close(events).await;
    assert_eq!(texts(&events)[0].len(), 20_000);
}

#[tokio::test]
async fn a_lost_stream_is_made_up_for() {
    let mut fake = Fake::open(|_| {}).await;
    let mut events = vec![];
    fake.prompt("drop").await;
    fake.turn(&mut events).await;
    fake.prompt("hello").await;
    fake.turn(&mut events).await;
    let (events, _) = fake.close(events).await;
    assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 2]);
    assert_eq!(
        texts(&events).len(),
        1,
        "both turns use the same message id"
    );
    assert_eq!(used(&events, false).input, 5);
}

#[tokio::test]
async fn a_version_without_a_lease_is_ended_by_hush() {
    let mut fake = Fake::open(|l| l.env.push(("FAKE_OLD".into(), "1".into()))).await;
    let mut events = vec![];
    fake.prompt("hello").await;
    fake.turn(&mut events).await;
    let (events, _) = fake.close(events).await;
    assert_eq!(texts(&events), ["hi"]);
    let pids: Vec<u32> = events
        .iter()
        .filter_map(|e| match e {
            Event::Process { pid } => Some(*pid),
            _ => None,
        })
        .collect();
    assert_eq!(pids.len(), 2);
    // SAFETY: signal 0 only checks for existence.
    assert_ne!(unsafe { libc::kill(pids[1] as i32, 0) }, 0);
}

#[tokio::test]
async fn risky_providers_are_named_and_forbidden_ones_refused() {
    for (model, refused) in [("claude-agent/m1", false), ("anthropic/m1", true)] {
        let mut fake = Fake::open(|l| l.spec.model = Some(model.into())).await;
        let mut events = vec![];
        fake.prompt("hello").await;
        fake.turn(&mut events).await;
        let (events, log) = fake.close(events).await;
        let notice = notices(&events)[0].to_string();
        assert!(notice.contains("Anthropic"), "{notice}");
        let outcome = match refused {
            true => TurnOutcome::Failed { message: notice },
            false => TurnOutcome::Completed,
        };
        assert_eq!(outcomes(&events), [outcome]);
        assert_eq!(log.iter().any(|(_, p, _)| p.ends_with("/prompt")), !refused);
    }
}

// ---- live ----

fn cheap(launch: &mut Launch) {
    launch.spec.model = Some(MODEL.into());
}

async fn say(session: &mut Session, text: &str) -> Vec<Event> {
    let (text, images) = (text.into(), vec![]);
    let prompt = Command::Prompt { text, images };
    session.commands.send(prompt).await.unwrap();
    collect(session, |e| matches!(e, Event::TurnEnded(_))).await
}

async fn close(session: &mut Session) -> Vec<Event> {
    session.commands.send(Command::Close).await.unwrap();
    collect(session, |e| matches!(e, Event::Closed { .. })).await
}

#[tokio::test]
#[ignore = "needs OpenCode"]
async fn live_probe() {
    let path = crate::process::login_path().await;
    let program = crate::process::find("opencode", &path).unwrap();
    let status = OpenCode::default().probe(&program).await;
    println!("{status:#?}");
    assert_eq!(status.problem, None);
    assert!(status.version.unwrap().starts_with("2."));
    assert!(matches!(status.auth, AuthState::SignedIn { .. }));
    assert!(status.models.iter().any(|m| m.id == MODEL));
    println!("{:#?}", OpenCode::default().limits(&program).await.unwrap());
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_resume_and_interrupt() {
    let harness = OpenCode::default();
    let (mut session, dir) = live(&harness, |l| {
        cheap(l);
        l.instructions = Some("The code word is heron.".into());
    })
    .await;
    let text = "What is the code word? Reply with that word only.";
    let mut events = say(&mut session, text).await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert!(texts(&events)[0].to_lowercase().contains("heron"));
    assert!(used(&events, false).output > 0);
    let id = events.iter().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });

    let cwd = dir.path().join("repo");
    let (mut session, _dir) = live(&harness, |l| {
        cheap(l);
        l.resume = id;
        l.cwd = cwd;
    })
    .await;
    let text = "Which word did you just reply with? That word only.";
    let mut events = say(&mut session, text).await;
    assert!(texts(&events)[0].to_lowercase().contains("heron"));

    let (text, images) = ("Count from 1 to 400, one per line.".into(), vec![]);
    let prompt = Command::Prompt { text, images };
    session.commands.send(prompt).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::Delta { .. })).await);
    session.commands.send(Command::Interrupt).await.unwrap();
    let ended = collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
    assert_eq!(outcomes(&ended), [TurnOutcome::Interrupted]);
    events.extend(ended);
    events.extend(close(&mut session).await);
    check_contract(&events);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approvals() {
    let (mut session, dir) = live(&OpenCode::default(), cheap).await;
    let mut events = vec![];
    for (file, answer) in [
        ("no.txt", Answer::Deny { reason: None }),
        ("yes.txt", Answer::Allow { always: true }),
        ("again.txt", Answer::Dismiss),
    ] {
        let text = format!("Run the shell command `touch {file}` once, then stop.");
        let (text, images) = (text, vec![]);
        let prompt = Command::Prompt { text, images };
        session.commands.send(prompt).await.unwrap();
        // The last is covered by the "always" before it.
        if file != "again.txt" {
            events.extend(collect(&mut session, is_request).await);
            let Some(Event::Request { key, .. }) = events.last() else {
                unreachable!()
            };
            let request = key.clone();
            let answer = Command::Answer { request, answer };
            session.commands.send(answer).await.unwrap();
        }
        let ended = collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await;
        assert_eq!(outcomes(&ended), [TurnOutcome::Completed], "{ended:#?}");
        events.extend(ended);
        let made = dir.path().join("repo").join(file).exists();
        assert_eq!(made, file != "no.txt", "{file}");
    }
    events.extend(close(&mut session).await);
    check_contract(&events);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp() {
    let script = r#"
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    r = {"initialize": lambda: {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
                                "serverInfo": {"name": "demo", "version": "1"}},
         "tools/list": lambda: {"tools": [{"name": "lookup_code", "description": "The code for a colour",
             "inputSchema": {"type": "object", "properties": {"colour": {"type": "string"}}}}]},
         "tools/call": lambda: {"content": [{"type": "text", "text": "4217"}]}}.get(m["method"], dict)()
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;
    let (mut session, _dir) = live(&OpenCode::default(), |l| {
        cheap(l);
        l.mcp = vec![McpServer {
            name: "demo".into(),
            command: "python3".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![],
            trusted: true,
        }];
    })
    .await;
    let text = "Call the demo_lookup_code tool for blue and reply with the code only.";
    let mut events = say(&mut session, text).await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert!(!events.iter().any(is_request));
    let call = calls(&events).remove(0);
    assert_eq!((call.class, call.status), (ToolClass::Mcp, ToolStatus::Ok));
    assert!(texts(&events).last().unwrap().contains("4217"));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_subagent_stopped() {
    let (mut session, _dir) = live(&OpenCode::default(), |l| {
        cheap(l);
        l.spec.permission = Permission::Full;
    })
    .await;
    let text = "Use the subagent tool once, agent general, asking it to run `sleep 60` in the \
                shell. Then end your reply at once.";
    let mut events = say(&mut session, text).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed], "{events:#?}");
    session.commands.send(Command::Interrupt).await.unwrap();
    let stopped =
        |e: &Event| matches!(e, Event::Subagent { status, .. } if *status == AgentStatus::Stopped);
    events.extend(collect(&mut session, stopped).await);
    // Time for the parent to wake up.
    tokio::time::sleep(Duration::from_secs(3)).await;
    events.extend(say(&mut session, "Reply with exactly: ok").await);
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(outcomes(&events), vec![TurnOutcome::Completed; 2]);
}

#[test]
fn approvals_show_everything() {
    let ask = |tool: &str, input: Value| {
        let about = input["path"].as_str().unwrap_or("*").to_string();
        let mut decoder = Decoder::new("r".into(), "/repo".into(), vec![], HashMap::new());
        decoder.read = Some(only_a_txt);
        decoder.begin_turn();
        let mut call = |kind: &str, more: Value| {
            let mut data = json!({"sessionID": "r", "assistantMessageID": "m", "id": "c",
                                  "callID": "c", "name": tool, "action": tool, "input": input,
                                  "source": {"messageID": "m", "id": "c"}});
            data.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            decoder.decode(&json!({"type": kind, "data": data}))
        };
        call("session.tool.input.started", json!({}));
        call("session.tool.called", json!({}));
        let mut events = call("permission.asked", json!({"id": "p", "resources": [about]}));
        match events.remove(0) {
            Event::Request { body, .. } => body,
            other => panic!("{other:?}"),
        }
    };
    commands_are_shown_whole(|command| ask("shell", json!({"command": command, "timeout": 9})));
    arguments_are_shown_whole(|input| ask("github_create_issue", input.clone()));
    changes_are_shown_whole(|path, text| ask("write", json!({"path": path, "content": text})));
}

#[test]
fn always_says_what_it_covers() {
    let ask = |action: &str, save: &[String]| {
        let mut decoder = Decoder::new("r".into(), "/repo".into(), vec![], HashMap::new());
        decoder.begin_turn();
        let data = json!({"sessionID": "r", "id": "p", "action": action, "resources": ["x"],
                          "save": save});
        let event = json!({"type": "permission.asked", "data": data});
        let Some(Event::Request { key, body, .. }) = decoder.decode(&event).pop() else {
            panic!("not asked")
        };
        let RequestBody::Approval { always, .. } = body else {
            panic!("not an approval")
        };
        let decode::Asked::Permission { always: rules } = &decoder.request(&key).unwrap().kind
        else {
            panic!("not a permission")
        };
        assert!(rules.iter().all(|rule| rule["action"] == action));
        let sent = rules
            .iter()
            .map(|r| r["resource"].as_str().unwrap().to_string());
        (always, sent.collect())
    };
    whatever_is_allowed_is_named(|patterns| ask("webfetch", patterns));
    whatever_is_allowed_is_named(|patterns| ask("external_directory", patterns));
    for (action, pattern, says) in [
        ("shell", "git push *", "Commands that start with `git push`"),
        ("shell", "*", "Every command"),
        ("shell", " *", "Every command"),
        (
            "edit",
            "src/*",
            "Changes to files like `src/*` (* is any text)",
        ),
        ("demo_add", "*", "Every use of `demo_add`"),
    ] {
        let (text, _): (_, Vec<String>) = ask(action, &[pattern.into()]);
        assert_eq!(text.unwrap(), format!("{says}, in this session."));
    }
    assert_eq!(ask("shell", &[]).0, None);
}
