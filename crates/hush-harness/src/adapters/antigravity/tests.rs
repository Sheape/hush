use super::*;
use crate::{
    McpServer,
    testing::{asked_about, check_contract, collect, fixture, fixture_path, install, live, texts},
};
use hush_core::{
    agent::AgentStatus,
    time::Timestamp,
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::Tokens,
};
use std::collections::BTreeMap;

// Recordings.

const REPO: &str = "/Users/dev/work/repo";

fn decoder(resume: Option<&str>, earlier: Option<Totals>) -> Decoder {
    let names = Names {
        cwd: REPO.into(),
        servers: vec![],
    };
    Decoder::new(names, None, resume.map(Into::into), earlier)
}

fn replay_with(mut decoder: Decoder, name: &str) -> Vec<Event> {
    let mut events = vec![Event::Process { pid: 1 }];
    for line in fixture(&format!("antigravity/{name}.ndjson")) {
        events.extend(decoder.decode(&line));
    }
    let message = "gone".into();
    events.extend(decoder.end(TurnOutcome::Failed { message }));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    events
}

fn replay(name: &str) -> Vec<Event> {
    replay_with(decoder(None, None), name)
}

fn outcomes(events: &[Event]) -> Vec<&TurnOutcome> {
    let found = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome),
        _ => None,
    });
    found.collect()
}

/// The last word on each tool call, in order of appearance.
fn calls(events: &[Event]) -> Vec<ToolCall> {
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

fn titles(events: &[Event]) -> Vec<(ToolClass, String, ToolStatus)> {
    let calls = calls(events).into_iter();
    calls.map(|c| (c.class, c.title, c.status)).collect()
}

/// What the store would hold: the last record under each key.
fn usage(events: &[Event]) -> Vec<Tokens> {
    let mut records: Vec<(&str, Tokens)> = vec![];
    for event in events {
        if let Event::Usage { key, tokens, .. } = event {
            match records.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = *tokens,
                None => records.push((key, *tokens)),
            }
        }
    }
    records.into_iter().map(|(_, tokens)| tokens).collect()
}

fn used(input: u64, cache_read: u64, output: u64, reasoning: u64) -> Tokens {
    Tokens {
        input,
        cache_read,
        cache_write: 0,
        output,
        reasoning,
    }
}

fn notices(events: &[Event]) -> Vec<&str> {
    let found = events.iter().filter_map(|e| match e {
        Event::Item {
            body: ItemBody::Notice { text, .. },
            ..
        } => Some(text.as_str()),
        _ => None,
    });
    found.collect()
}

#[test]
fn every_recording_keeps_the_contract() {
    let mut seen = 0;
    for entry in std::fs::read_dir(fixture_path("antigravity")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if let Some(name) = name.strip_suffix(".ndjson")
            && !name.ends_with(".stdin")
        {
            replay(name);
            seen += 1;
        }
    }
    assert!(seen > 30, "{seen}");
}

#[test]
fn text_turn() {
    let events = replay("text-turn");
    assert_eq!(
        events[1],
        Event::Ready {
            session: Some("b2e2dc72-0415-574c-9928-62dad44a3e97".into()),
            model: Some("gemini-4-hydrogen".into()),
        }
    );
    assert_eq!(events[2], Event::TurnStarted);
    assert_eq!(texts(&events), ["apple"]);
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
}

#[test]
fn cumulative_usage_is_split_into_turns() {
    let events = replay("two-turns");
    assert_eq!(texts(&events)[0], "ok");
    assert!(texts(&events)[1].starts_with("Rivers are the lifeblood of our planet, carving"));
    assert!(texts(&events)[1].ends_with("cycle moving.\n\n7"));
    assert_eq!(
        usage(&events),
        [used(23191, 0, 30, 28), used(2283, 21142, 1043, 890)]
    );
    let context = events.iter().rev().find_map(|e| match e {
        Event::Context { context, .. } => Some(context.used),
        _ => None,
    });
    assert_eq!(context, Some(2283 + 21142 + 1043));
}

#[test]
fn a_resumed_conversation_reports_only_the_new_turn() {
    let id = "a7bdc37f-70d1-59b0-927a-f32fc1d43cbf";
    let mut first = decoder(None, None);
    for line in fixture("antigravity/interrupt-tool.ndjson") {
        first.decode(&line);
    }
    let known = first.totals;
    assert_eq!(known.unwrap().turns, 1);
    let turn = [used(2221, 21490, 51, 44)];
    let events = replay_with(decoder(Some(id), known), "resume");
    assert_eq!(usage(&events), turn);
    assert_eq!(texts(&events), ["`sleep 47`"]);
    // Without what came before, the turn's steps are added up instead.
    assert_eq!(usage(&replay_with(decoder(Some(id), None), "resume")), turn);
    // Likewise when turns happened elsewhere in between.
    let events = replay_with(decoder(Some(id), known), "resume-other-model");
    assert_eq!(usage(&events), [used(33289, 0, 42, 35)]);
}

#[test]
fn tools() {
    let events = replay("tool-use");
    use {ToolClass::*, ToolStatus::*};
    assert_eq!(
        titles(&events),
        [
            (Read, "README.md".into(), Ok),
            (Command, "ls -a .".into(), Ok)
        ]
    );
    let command = &calls(&events)[1];
    assert_eq!(command.output, ".\t\t..\t\t.git\t\tREADME.md\n");
    assert_eq!(command.exit_code, Some(0));
    assert_eq!(texts(&events), ["The magic word is walnut."]);
    assert_eq!(usage(&events), [used(27502, 23713, 294, 163)]);

    let events = replay("tools-misc");
    let failed = &calls(&events)[2];
    assert_eq!((failed.status, failed.exit_code), (Failed, Some(1)));
    assert_eq!(failed.title, "ls /nope-does-not-exist");
}

#[test]
fn both_shapes_of_mcp_calls() {
    let call = |name| calls(&replay(name)).pop().unwrap();
    let lazy = call("mcp-add-dir");
    assert_eq!(lazy.title, "hushdemo: get_weather");
    assert_eq!(
        (lazy.class, lazy.name.as_str()),
        (ToolClass::Mcp, "get_weather")
    );
    assert_eq!(lazy.input, json!({"city": "Oslo"}));
    assert_eq!(lazy.output, "Oslo: 21C, sunny");
    let direct = call("mcp-denied");
    assert_eq!(direct.title, "hushdemo: get_weather");
    assert_eq!(direct.input, json!({"city": "Oslo"}));
}

#[test]
fn a_denial_by_antigravity_is_not_passed_off_as_success() {
    for (name, tool) in [
        ("perm-default", "Edit"),
        ("perm-accept-edits", "Bash"),
        ("hook-crash", "Bash"),
        ("mcp-denied", "McpHushdemoGetWeather"),
    ] {
        let events = replay(name);
        let [notice] = notices(&events)[..] else {
            panic!("{name}: {events:#?}")
        };
        assert!(notice.contains(tool), "{notice}");
        let last = calls(&events).pop().unwrap();
        assert_eq!(last.status, ToolStatus::Declined, "{name}");
        assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    }
}

#[test]
fn a_denial_through_the_hook_lets_the_turn_go_on() {
    let events = replay("perm-hook");
    use ToolStatus::*;
    let statuses: Vec<_> = calls(&events).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [Ok, Ok, Declined]);
    assert_eq!(notices(&events), [""; 0]);
    assert_eq!(
        texts(&events),
        ["Steps 1 and 2 succeeded; step 3 was denied."]
    );
}

#[test]
fn a_request_names_its_call_once_the_stream_has_shown_it() {
    let hooks = fixture("antigravity/hook-pretooluse.input.jsonl").into_iter();
    let hooks: Vec<Ask> = hooks.map(|v| serde_json::from_value(v).unwrap()).collect();
    let approval = RequestBody::Approval {
        title: "x".into(),
        detail: None,
        always: None,
    };
    let about = |early: bool| {
        let mut decoder = decoder(None, None);
        let mut events = vec![Event::Process { pid: 1 }];
        for line in fixture("antigravity/perm-hook.ndjson") {
            let step = &line["step_update"];
            let hook = hooks.iter().find(|h| {
                step["conversation_id"] == h.conversation_id && step["step_index"] == h.step_idx
            });
            let hook = hook.filter(|_| step["state"] == "ACTIVE");
            if !early {
                events.extend(decoder.decode(&line));
            }
            if let Some(hook) = hook {
                events.extend(decoder.hook(hook, None));
                events.push(decoder.request(hook, approval.clone()));
            }
            if early {
                events.extend(decoder.decode(&line));
            }
        }
        events.push(Event::Closed { error: None });
        check_contract(&events);
        let about = asked_about(&events).into_iter();
        about.map(|t| t.map(String::from)).collect::<Vec<_>>()
    };
    let shown = ["hooked.txt", "date +%Y", "curl -sI https://example.com"];
    assert_eq!(about(false), shown.map(|t| Some(t.to_string())));
    assert_eq!(about(true), [None, None, None]);
}

fn subagents(events: &[Event]) -> Vec<(Option<&str>, AgentStatus)> {
    let found = events.iter().filter_map(|e| match e {
        Event::Subagent { name, status, .. } => Some((name.as_deref(), *status)),
        _ => None,
    });
    found.collect()
}

#[test]
fn a_subagent_works_until_the_turn_ends() {
    let events = replay("subagent");
    use AgentStatus::*;
    assert_eq!(
        subagents(&events),
        [(Some("README Reader"), Working), (None, Done)]
    );
    assert_eq!(usage(&events), [used(28026, 42968, 409, 263)]);
}

#[test]
fn a_subagents_hook_may_overtake_the_stream() {
    let hooks: Vec<Ask> = fixture("antigravity/hook-pretooluse.input.jsonl")
        .into_iter()
        .map(|v| serde_json::from_value(v).unwrap())
        .collect();
    let child = |tool: &str| {
        let mut found = hooks.iter().filter(|h| h.subagent().is_some());
        found.find(|h| h.tool_call.name == tool).unwrap()
    };
    let mut decoder = decoder(None, None);
    let mut events = vec![Event::Process { pid: 1 }];
    let approval = RequestBody::Approval {
        title: "x".into(),
        detail: None,
        always: None,
    };
    for line in fixture("antigravity/subagent-hook.ndjson") {
        let step = &line["step_update"];
        if step["step_type"] == "subagent" && step["state"] == "DONE" {
            events.extend(decoder.hook(child("read_file"), None));
            events.push(decoder.request(child("read_file"), approval.clone()));
        }
        if step["step_index"] == 5 {
            events.extend(decoder.hook(child("send_message"), None));
        }
        events.extend(decoder.decode(&line));
    }
    events.push(Event::Closed { error: None });
    check_contract(&events);
    use AgentStatus::*;
    assert_eq!(
        subagents(&events),
        [
            (Some("README Reader"), Working),
            (Some("README Reader"), Working),
            (None, Done)
        ]
    );
    let asker = events.iter().find_map(|e| match e {
        Event::Request { agent, .. } => agent.as_deref(),
        _ => None,
    });
    assert_eq!(asker, Some("4023d6d0-d01d-55a8-a1b4-7024641d796f"));
}

#[test]
fn an_interrupt_closes_what_was_open() {
    let events = replay("interrupt-text");
    assert_eq!(outcomes(&events), [&TurnOutcome::Interrupted]);
    assert!(texts(&events)[0].ends_with("to find safe harbor"));
    // The interrupted step itself never reports usage; only the result does.
    assert_eq!(usage(&events), [used(23200, 0, 365, 290)]);
    for name in ["interrupt-tool", "sigterm-tool", "hook-interrupt"] {
        let events = replay(name);
        assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
        assert_eq!(outcomes(&events), [&TurnOutcome::Interrupted]);
    }
}

#[test]
fn errors_say_what_to_do() {
    let error = |name: &str| {
        let mut decoder = decoder(None, None);
        for line in fixture(&format!("antigravity/{name}.ndjson")) {
            decoder.decode(&line);
        }
        decoder.complaint.unwrap()
    };
    assert_eq!(
        error("not-logged-in"),
        "Antigravity is signed out; run `agy login` in a terminal."
    );
    assert!(
        error("bad-model").ends_with("not recognized as a known model or custom model in settings")
    );
    assert!(error("bad-conversation").ends_with("not found"));

    // The same with a prompt already sent.
    let mut decoder = decoder(None, None);
    decoder.begin();
    let line = &fixture("antigravity/slash-usage.ndjson")[1];
    let events = decoder.decode(line);
    let [TurnOutcome::Failed { message }] = outcomes(&events)[..] else {
        panic!("{events:?}")
    };
    assert!(
        message.starts_with("/usage is answered by the CLI itself"),
        "{message}"
    );

    decoder.begin();
    let quota = json!({"event": "result", "result": {"status": "ERROR", "error": "Quota reached"}});
    let events = decoder.decode(&quota);
    assert!(matches!(
        outcomes(&events)[..],
        [TurnOutcome::LimitReached { .. }]
    ));
}

#[test]
fn unknown_events_are_skipped() {
    let mut decoder = decoder(None, None);
    decoder.begin();
    for line in [
        json!({"event": "brand_new"}),
        json!({"event": "step_update"}),
        json!({"event": "step_update", "step_update": {"step_type": "new", "state": "NEW"}}),
        json!([1]),
    ] {
        assert_eq!(decoder.decode(&line), []);
    }
}

// Reports.

fn captured(name: &str) -> Captured {
    let text = std::fs::read_to_string(fixture_path(&format!("antigravity/{name}"))).unwrap();
    Captured {
        code: Some(0),
        stdout: text.trim().into(),
        stderr: String::new(),
    }
}

#[test]
fn plan_limits() {
    let limits = read_usage(captured("usage.json")).unwrap().unwrap();
    let windows: Vec<_> = limits
        .windows
        .iter()
        .map(|w| {
            let used = (w.used_percent * 100.0).round() / 100.0;
            (
                w.label.as_str(),
                used,
                w.resets_at.map(|t| t.0),
                w.length_secs,
            )
        })
        .collect();
    let at = |ms| Some(Timestamp(ms).0);
    assert_eq!(
        windows,
        [
            ("Session", 5.58, at(1_798_167_615_000), Some(18_000)),
            ("Weekly", 3.9, at(1_798_327_051_000), Some(604_800)),
            ("Claude and GPT session", 0.0, None, Some(18_000)),
            ("Claude and GPT weekly", 0.0, None, Some(604_800)),
        ]
    );
    let signed_out = Captured {
        stdout: "Error: Please sign in to view account usage".into(),
        ..captured("usage.json")
    };
    assert!(matches!(
        read_usage(signed_out),
        Err(HarnessError::SignedOut { .. })
    ));
}

#[test]
fn models_are_grouped_by_effort() {
    let text = captured("models.txt").stdout;
    let models = read_models(&text, Some("gemini-4-hydrogen-high"));
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-helium",
            "gemini-4-hydrogen",
            "gemini-pro-orchestrator-neon",
            "gemini-pro-orchestrator",
            "claude-opus-5-5",
            "claude-sonnet-5-5"
        ]
    );
    use Effort::*;
    let hydrogen = &models[3];
    assert_eq!(hydrogen.label, "Gemini Hydrogen");
    assert_eq!(hydrogen.efforts, [Low, Medium, High, XHigh]);
    assert_eq!(
        (hydrogen.is_default, hydrogen.default_effort),
        (true, Some(High))
    );
    assert_eq!(models[4].label, "Orchestrator (Neon)");
    assert_eq!(models[4].efforts, []);
    assert_eq!(models.iter().filter(|m| m.is_default).count(), 1);

    let million = Tokens {
        input: 1_000_000,
        ..Tokens::default()
    };
    let priced = |m: &ModelInfo| {
        hush_core::prices::estimate(HarnessKind::Antigravity, &m.id, &million).is_some()
    };
    for model in &models {
        assert_eq!(
            priced(model),
            !model.id.contains("orchestrator"),
            "{}",
            model.id
        );
    }
}

#[test]
fn old_versions() {
    assert!(is_too_old("1.5.29"));
    assert!(!is_too_old("1.5.30"));
    assert!(!is_too_old("1.6.4"));
    assert!(!is_too_old("nightly"));
}

// The command line and the folder.

fn spec(model: Option<&str>, effort: Option<Effort>, permission: Permission) -> AgentSpec {
    AgentSpec {
        harness: HarnessKind::Antigravity,
        model: model.map(Into::into),
        effort,
        permission,
    }
}

#[test]
fn command_line() {
    let line = |spec: AgentSpec, resume| {
        let mut words = arguments(&spec, resume, Path::new("/f"));
        // Built together with the app, serde_json keeps keys in the order of writing.
        for word in words.iter_mut().filter(|w| w.starts_with('{')) {
            let keys: BTreeMap<String, Value> = serde_json::from_str(word).unwrap();
            *word = serde_json::to_string(&keys).unwrap();
        }
        words.join(" ")
    };
    let io = "--input-format stream-json --output-format stream-json";
    let ask = r#"--settings {"agentMode":"","allowNonWorkspaceAccess":false,"toolPermission":"request-review"} --add-dir /f"#;
    assert_eq!(
        line(spec(None, None, Permission::Ask), None),
        format!("{io} {ask}")
    );
    assert_eq!(
        line(spec(Some("m-low"), None, Permission::Ask), Some("id")),
        format!("{io} --model m-low --conversation id {ask}")
    );
    // Antigravity rejects two efforts at once.
    assert_eq!(
        line(
            spec(Some("m-low"), Some(Effort::High), Permission::Ask),
            None
        ),
        format!("{io} --model m --effort high {ask}")
    );
    // Whatever is allowed, a broken hook must leave everything denied.
    assert_eq!(
        line(spec(None, None, Permission::AcceptEdits), None),
        format!("{io} {ask}")
    );
    assert_eq!(
        line(spec(None, None, Permission::Full), None),
        format!("{io} {ask}")
    );
    assert_eq!(
        line(spec(None, None, Permission::Plan), None),
        format!(
            r#"{io} --mode plan --settings {{"allowNonWorkspaceAccess":false,"toolPermission":"request-review"}} --add-dir /f"#
        )
    );
}

fn launch(dir: &Path, program: &Path) -> Launch {
    let [cwd, scratch] = ["repo", "scratch"].map(|d| dir.join(d));
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    Launch {
        program: program.into(),
        cwd,
        spec: spec(Some("m"), None, Permission::Ask),
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch,
        helper: "/usr/bin/false".into(),
    }
}

#[test]
fn the_folder_holds_hook_servers_and_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(dir.path(), Path::new("agy"));
    launch.helper = "/it's here/hush".into();
    launch.instructions = Some("Be brief.".into());
    launch.mcp = vec![McpServer {
        name: "hush".into(),
        command: "/bin/hush".into(),
        args: vec!["mcp".into()],
        env: vec![("TOKEN".into(), "t".into())],
        trusted: true,
    }];
    write_folder(&launch, Path::new("/s p/agy.sock")).unwrap();
    let folder = folder(&launch);
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    let hooks: Value = serde_json::from_str(&read(".agents/hooks.json")).unwrap();
    let hook = &hooks["hush"]["PreToolUse"][0];
    assert_eq!(hook["matcher"], "*");
    assert_eq!(
        hook["hooks"][0]["command"],
        r"'/it'\''s here/hush' relay '/s p/agy.sock'"
    );
    let mcp: Value = serde_json::from_str(&read(".agents/mcp_config.json")).unwrap();
    assert_eq!(
        mcp["mcpServers"]["hush"],
        json!({"command": "/bin/hush", "args": ["mcp"], "env": {"TOKEN": "t"}, "timeoutSeconds": 86400})
    );
    assert_eq!(read("AGENTS.md"), "Be brief.");

    // A later session without them must not find the old ones.
    launch.instructions = None;
    launch.mcp.clear();
    write_folder(&launch, Path::new("/s")).unwrap();
    assert!(!folder.join("AGENTS.md").exists());
    assert!(!folder.join(".agents/mcp_config.json").exists());
}

#[test]
fn a_long_scratch_path_gets_a_socket_elsewhere() {
    use std::os::unix::fs::PermissionsExt;
    let long = PathBuf::from("/x".repeat(60));
    let socket = Socket::new(&long).unwrap();
    let dir = socket.dir.clone().unwrap();
    assert!(socket.path.as_os_str().len() <= 100);
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    let listener = std::os::unix::net::UnixListener::bind(&socket.path).unwrap();
    drop((listener, socket));
    assert!(!dir.exists());
}

// Sessions with a stand-in for `agy` that calls the hook the way it does.

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, signal, subprocess, sys, threading, time

args = sys.argv[1:]
option = lambda name: args[args.index(name) + 1] if name in args else None
conversation = option("--conversation") or "c1"
folder = option("--add-dir")
store = os.path.join(folder, "..", "fake.json")
step, turns = json.load(open(store)) if os.path.exists(store) else (0, 0)
lock = threading.Lock()

def out(value):
    # An interrupt in the middle would print too, and wait for the lock for good.
    signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGINT})
    with lock:
        print(json.dumps(value), flush=True)
    signal.pthread_sigmask(signal.SIG_UNBLOCK, {signal.SIGINT})

def update(at, state, kind, **more):
    out({"event": "step_update", "step_update": {
        "conversation_id": conversation, "step_index": at, "state": state, "step_type": kind, **more}})

def end(status="SUCCESS", **more):
    global turns
    turns += 1
    json.dump((step, turns), open(store, "w"))
    usage = {"input_tokens": 100 * turns, "output_tokens": 10 * turns}
    out({"event": "result", "result": {
        "conversation_id": conversation, "status": status, "num_turns": turns, "usage": usage, **more}})

def say(text):
    global step
    update(step, "DONE", "agent_response", text_delta=text, usage={"input_tokens": 100, "output_tokens": 10})
    step += 1

def interrupted(*_):
    end("ERROR", error="interrupted", finished_reason="interrupted")
    os._exit(1)

def tool(at, line, root=None):
    info = {"name": "run_command", "parameters": {"CommandLine": line}}
    update(at, "ACTIVE", "tool", tool_info=info)
    answer = hook(at, "run_command", {"CommandLine": line}, root)
    if answer.get("decision") == "auto_approve":
        update(at, "DONE", "tool", tool_info={**info, "output": "Command exited with code 0.\n\nCommand output:\nok\r\n"})
    else:
        message = "tool call denied by pre-tool hook: " + answer.get("reason", "")
        update(at, "ERROR", "tool", tool_info={**info, "error": {"message": message}})
    return answer

def hook(at, name, call, root=None, limit=None):
    hooks = json.load(open(os.path.join(folder, ".agents", "hooks.json")))
    command = hooks["hush"]["PreToolUse"][0]["hooks"][0]["command"]
    ask = {"conversationId": conversation, "rootConversationId": root or conversation, "stepIdx": at,
           "toolCall": {"id": f"call{at}", "name": name, "args": call}}
    try:
        done = subprocess.run(["sh", "-c", "exec " + command], input=json.dumps(ask), text=True,
                              capture_output=True, timeout=limit)
    except subprocess.TimeoutExpired:
        return {}
    return json.loads(done.stdout) if done.returncode == 0 else {}

signal.signal(signal.SIGINT, interrupted)
out({"event": "init", "conversation_id": conversation, "init": {"model": option("--model")}})
for line in sys.stdin:
    verb, _, rest = json.loads(line)["message"]["content"].partition(" ")
    update(step, "DONE", "user_input")
    step += 1
    if verb == "args":
        say(" ".join(args))
    elif verb == "run":
        lines = rest.split("&")
        calls = [threading.Thread(target=tool, args=(step + n, l)) for n, l in enumerate(lines)]
        step += len(lines)
        [c.start() for c in calls]
        [c.join() for c in calls]
        say("ran")
    elif verb == "stranger":
        say(json.dumps(tool(step, "date", root="someone else")))
    elif verb == "impatient":
        say(json.dumps(hook(step, "run_command", {"CommandLine": "date"}, limit=1)))
    elif verb == "question":
        say(hook(step, "ask_question", {"questions": [{"question": "Tea?", "options": ["Yes", "No"]}]})["reason"])
    elif verb == "write":
        path = os.path.join(os.getcwd(), "a.txt")
        update(step, "ACTIVE", "tool", tool_info={"name": "write_file", "parameters": {"Path": path}})
        hook(step, "write_file", {"Path": path, "Content": "new\n"})
        open(path, "w").write("new\n")
        update(step, "DONE", "tool", tool_info={"name": "write_file", "parameters": {"Path": path}})
        step += 1
    elif verb == "sleep":
        update(step, "ACTIVE", "tool", tool_info={"name": "run_command", "parameters": {"CommandLine": "sleep"}})
        step += 1
        time.sleep(60)
    elif verb == "hang":
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        update(step, "ACTIVE", "agent_response", text_delta="I will not")
        time.sleep(60)
    elif verb == "crash":
        update(step, "ACTIVE", "tool", tool_info={"name": "run_command", "parameters": {"CommandLine": "x"}})
        print("error: boom", file=sys.stderr, flush=True)
        os._exit(3)
    end()
"#;

const RELAY: &str = r#"#!/usr/bin/env python3
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[2])
s.sendall(sys.stdin.buffer.read())
s.shutdown(socket.SHUT_WR)
answer = b"".join(iter(lambda: s.recv(4096), b""))
sys.stdout.buffer.write(answer)
sys.exit(0 if answer else 1)
"#;

fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    install(&path, text);
    path
}

struct Fake {
    dir: tempfile::TempDir,
    session: Session,
    seen: Vec<Event>,
}

async fn fake(edit: impl FnOnce(&mut Launch)) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = launch(dir.path(), &script(dir.path(), "agy", FAKE));
    launch.helper = script(dir.path(), "relay", RELAY);
    edit(&mut launch);
    let harness = Antigravity {
        stop_grace: Duration::from_millis(1500),
    };
    let session = harness.open(launch).await.unwrap();
    Fake {
        dir,
        session,
        seen: vec![],
    }
}

impl Fake {
    async fn send(&self, command: Command) {
        self.session.commands.send(command).await.unwrap();
    }

    async fn prompt(&self, text: &str) {
        self.send(prompt(text)).await;
    }

    async fn until(&mut self, until: impl Fn(&Event) -> bool) -> Vec<Event> {
        let events = collect(&mut self.session, until).await;
        self.seen.extend(events.clone());
        events
    }

    async fn turn(&mut self, text: &str) -> Vec<Event> {
        self.prompt(text).await;
        self.until(is_end).await
    }

    async fn request(&mut self) -> (String, RequestBody) {
        let events = self.until(|e| matches!(e, Event::Request { .. })).await;
        request(&events)
    }

    async fn finish(mut self) -> tempfile::TempDir {
        self.send(Command::Close).await;
        self.until(is_closed).await;
        check_contract(&self.seen);
        self.dir
    }
}

fn prompt(text: &str) -> Command {
    Command::Prompt {
        text: text.into(),
        images: vec![],
    }
}

fn is_end(event: &Event) -> bool {
    matches!(event, Event::TurnEnded(_))
}

fn is_closed(event: &Event) -> bool {
    matches!(event, Event::Closed { .. })
}

fn request(events: &[Event]) -> (String, RequestBody) {
    match events.last() {
        Some(Event::Request { key, body, .. }) => (key.clone(), body.clone()),
        other => panic!("{other:?}"),
    }
}

fn answer(request: &str, answer: Answer) -> Command {
    Command::Answer {
        request: request.into(),
        answer,
    }
}

const ALLOW: Answer = Answer::Allow { always: false };

#[tokio::test]
async fn parallel_approvals_are_answered_one_by_one() {
    let mut fake = fake(|_| {}).await;
    fake.prompt("run one&two").await;
    let mut open = [fake.request().await, fake.request().await];
    open.sort_by_key(|(key, _)| key.clone());
    let title = |body: &RequestBody| match body {
        RequestBody::Approval { title, .. } => title.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!([title(&open[0].1), title(&open[1].1)], ["one", "two"]);
    let reason = Some("not today".into());
    fake.send(answer(&open[1].0, Answer::Deny { reason })).await;
    fake.send(answer(&open[0].0, Answer::Allow { always: true }))
        .await;
    let events = fake.until(is_end).await;
    let calls = calls(&fake.seen);
    assert_eq!(
        (calls[0].status, calls[0].output.as_str()),
        (ToolStatus::Ok, "ok\n")
    );
    assert_eq!(calls[1].status, ToolStatus::Declined);
    assert!(
        calls[1]
            .output
            .ends_with("The user declined this in hush: not today")
    );
    assert_eq!(texts(&events), ["ran"]);

    // "Always" holds for the rest of the session.
    let events = fake.turn("run one").await;
    assert!(!events.iter().any(|e| matches!(e, Event::Request { .. })));
    fake.finish().await;
}

#[tokio::test]
async fn full_access_asks_nothing_but_still_passes_the_hook() {
    let mut fake = fake(|l| l.spec.permission = Permission::Full).await;
    let events = fake.turn("run rm").await;
    assert_eq!(calls(&events)[0].status, ToolStatus::Ok);
    fake.finish().await;
}

#[tokio::test]
async fn a_broken_hook_approves_nothing() {
    let mut fake = fake(|l| {
        l.helper = "/nope/hush".into();
        l.spec.permission = Permission::Full;
    })
    .await;
    let events = fake.turn("run rm").await;
    assert_eq!(calls(&events)[0].status, ToolStatus::Declined);
    fake.finish().await;
}

#[tokio::test]
async fn hooks_of_other_conversations_get_no_answer() {
    let mut fake = fake(|l| l.spec.permission = Permission::Full).await;
    let events = fake.turn("stranger").await;
    assert_eq!(texts(&events), ["{}"]);
    fake.finish().await;
}

#[tokio::test]
async fn a_question_reaches_the_user_and_back() {
    let mut fake = fake(|_| {}).await;
    fake.prompt("question").await;
    let (key, body) = fake.request().await;
    let RequestBody::Question { questions } = body else {
        panic!("{body:?}")
    };
    assert_eq!(questions[0].options[0].label, "Yes");
    let answers = vec![(questions[0].key.clone(), vec!["Yes".into()])];
    fake.send(answer(&key, Answer::Answers { answers })).await;
    let events = fake.until(is_end).await;
    assert_eq!(
        texts(&events),
        ["The user answered in hush.\nTea?\nAnswer: Yes"]
    );
    fake.finish().await;
}

#[tokio::test]
async fn an_edit_shows_its_diff() {
    let mut fake = fake(|l| std::fs::write(l.cwd.join("a.txt"), "old\n").unwrap()).await;
    fake.prompt("write").await;
    let (key, body) = fake.request().await;
    let diff = "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n";
    let RequestBody::Approval {
        title,
        detail,
        always,
    } = body
    else {
        panic!("{body:?}")
    };
    assert_eq!((&*title, detail.as_deref()), ("a.txt", Some(diff)));
    // Links are followed, so it is the whole path.
    let always = always.unwrap();
    let whole =
        always.starts_with("Changes to `/") && always.ends_with("/a.txt`, in this session.");
    assert!(whole, "{always}");
    fake.send(answer(&key, ALLOW)).await;
    let events = fake.until(is_end).await;
    assert_eq!(calls(&events)[0].diff.as_deref(), Some(diff));
    fake.finish().await;
}

#[tokio::test]
async fn a_request_closes_when_its_hook_is_gone() {
    let mut fake = fake(|_| {}).await;
    fake.prompt("impatient").await;
    let (key, _) = fake.request().await;
    let events = fake
        .until(|e| matches!(e, Event::RequestClosed { .. }))
        .await;
    assert_eq!(
        events.last(),
        Some(&Event::RequestClosed { key: key.clone() })
    );
    fake.send(answer(&key, ALLOW)).await;
    fake.until(is_end).await;
    fake.finish().await;
}

#[tokio::test]
async fn an_interrupted_session_goes_on_in_a_new_process() {
    let mut fake = fake(|_| {}).await;
    fake.turn("args").await;
    fake.prompt("run date").await;
    let (_, _) = fake.request().await;
    fake.send(Command::Interrupt).await;
    // Sent before the old process is gone.
    fake.prompt("args").await;
    let stopped = fake.until(is_end).await;
    assert_eq!(outcomes(&stopped), [&TurnOutcome::Interrupted]);
    let events = fake.until(is_end).await;
    assert!(
        texts(&events)[0].contains("--conversation c1"),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(e, Event::Process { .. })));
    // The totals grew by this much per turn, across both processes.
    assert_eq!(usage(&fake.seen), [used(100, 0, 10, 0); 3]);
    let dir = fake.finish().await;

    let mut launch = launch(dir.path(), &dir.path().join("agy"));
    launch.resume = Some("c1".into());
    let session = Antigravity::default().open(launch).await.unwrap();
    let mut later = Fake {
        dir,
        session,
        seen: vec![],
    };
    let events = later.turn("args").await;
    assert_eq!(usage(&events), [used(100, 0, 10, 0)]);
    later.finish().await;
}

#[tokio::test]
async fn an_ignored_interrupt_ends_the_process() {
    let mut fake = fake(|_| {}).await;
    fake.prompt("hang").await;
    fake.until(|e| matches!(e, Event::Item { .. })).await;
    fake.send(Command::Interrupt).await;
    let events = fake.until(is_closed).await;
    assert_eq!(outcomes(&events), [&TurnOutcome::Interrupted]);
    assert!(matches!(
        events.last(),
        Some(Event::Closed { error: Some(_) })
    ));
    check_contract(&fake.seen);
}

#[tokio::test]
async fn a_crash_fails_the_turn() {
    let mut fake = fake(|_| {}).await;
    fake.prompt("crash").await;
    let events = fake.until(is_closed).await;
    assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
    let message = "boom".to_string();
    let error = Some(message.clone());
    assert_eq!(outcomes(&events), [&TurnOutcome::Failed { message }]);
    assert_eq!(events.last(), Some(&Event::Closed { error }));
    check_contract(&fake.seen);
}

#[tokio::test]
async fn another_model_takes_another_process() {
    let mut fake = fake(|_| {}).await;
    fake.turn("args").await;
    let (model, effort) = (Some("other-low".to_string()), Some(Effort::High));
    fake.send(Command::SetModel { model, effort }).await;
    let events = fake.turn("args").await;
    let line = &texts(&events)[0];
    assert!(
        line.contains("--model other --effort high --conversation c1"),
        "{line}"
    );
    let model = events.iter().find_map(|e| match e {
        Event::Usage { model, .. } => Some(model.as_str()),
        _ => None,
    });
    assert_eq!(model, Some("other"));
    fake.finish().await;
}

// The real thing.

/// The cheapest there is.
const MODEL: &str = "gemini-4-hydrogen-low";

/// Stands in for `hush relay`.
fn relay_example() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let mut built = exe.ancestors().map(|dir| dir.join("examples/relay"));
    built
        .find(|path| path.is_file())
        .expect("run `cargo build -p hush-harness --example relay` first")
}

async fn real(edit: impl FnOnce(&mut Launch)) -> Fake {
    let edit = |launch: &mut Launch| {
        launch.spec.model = Some(MODEL.into());
        launch.helper = relay_example();
        edit(launch);
    };
    let (session, dir) = live(&Antigravity::default(), edit).await;
    Fake {
        dir,
        session,
        seen: vec![],
    }
}

fn session_id(events: &[Event]) -> String {
    let id = events.iter().rev().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    id.unwrap()
}

#[tokio::test]
#[ignore = "asks the installed agy, but spends nothing"]
async fn live_probe_and_limits() {
    let path = crate::process::login_path().await;
    let program = crate::process::find("agy", &path).unwrap();
    let harness = Antigravity::default();
    let status = harness.probe(&program).await;
    assert_eq!((&status.problem, status.usable()), (&None, true));
    assert!(
        status.models.iter().any(|m| m.is_default),
        "{:?}",
        status.models
    );
    let limits = harness.limits(&program).await.unwrap().unwrap();
    println!("{:?} {limits:#?}", status.version);
    assert_eq!(limits.windows[0].label, "Session");
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_resume_and_instructions() {
    let mut first = real(|l| {
        l.instructions = Some("End every answer with the word PAPAYA.".into());
    })
    .await;
    let events = first
        .turn("Remember the number 7341. Reply with just: ok")
        .await;
    println!("{events:#?}");
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    assert!(texts(&events).concat().contains("PAPAYA"));
    let id = session_id(&events);
    let dir = first.finish().await;

    let scratch = dir.path().join("scratch");
    let mut second = real(|l| {
        l.resume = Some(id.clone());
        l.scratch = scratch;
    })
    .await;
    let events = second
        .turn("Which number? Reply with just the number.")
        .await;
    assert_eq!(session_id(&events), id);
    assert!(texts(&events).concat().contains("7341"), "{events:#?}");
    println!("second turn: {:?}", usage(&events));
    second.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approvals() {
    let mut s = real(|_| {}).await;
    s.prompt(
        "Run these two shell commands one after the other, each in its own call, and go on if one \
         is denied. 1: touch one.txt 2: touch two.txt . No alternatives. Then say done.",
    )
    .await;
    for _ in 0..2 {
        let (key, body) = s.request().await;
        println!("{body:?}");
        let RequestBody::Approval { title, .. } = body else {
            panic!()
        };
        let decision = match title.contains("one.txt") {
            true => ALLOW,
            false => Answer::Deny { reason: None },
        };
        s.send(answer(&key, decision)).await;
    }
    let events = s.until(is_end).await;
    println!("{events:#?}");
    let repo = s.dir.path().join("repo");
    assert!(repo.join("one.txt").exists());
    assert!(!repo.join("two.txt").exists());
    let statuses: Vec<_> = calls(&s.seen).iter().map(|c| c.status).collect();
    assert_eq!(statuses, [ToolStatus::Ok, ToolStatus::Declined]);
    assert_eq!(notices(&s.seen), [""; 0]);
    s.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_a_broken_hook_denies() {
    let mut s = real(|l| {
        l.helper = "/usr/bin/false".into();
        l.spec.permission = Permission::Full;
    })
    .await;
    let events = s.turn("Run the shell command: touch one.txt").await;
    println!("{events:#?}");
    assert!(!s.dir.path().join("repo/one.txt").exists());
    assert_eq!(notices(&events).len(), 1);
    s.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_interrupt() {
    let mut s = real(|l| l.spec.permission = Permission::Full).await;
    s.prompt("Run the shell command: sleep 4711").await;
    let running = |e: &Event| matches!(e, Event::Item { body: ItemBody::Tool(c), .. } if c.status == ToolStatus::Running);
    s.until(running).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let asked = Instant::now();
    s.send(Command::Interrupt).await;
    let events = s.until(is_end).await;
    println!("stopped after {:?}", asked.elapsed());
    assert_eq!(outcomes(&events), [&TurnOutcome::Interrupted]);
    let events = s
        .turn("How many seconds was the sleep meant to take? Reply with just the number.")
        .await;
    assert!(texts(&events).concat().contains("4711"), "{events:#?}");
    println!("{:?}", usage(&s.seen));
    let left = std::process::Command::new("pgrep")
        .args(["-f", "^sleep 4711"])
        .output();
    assert_eq!(String::from_utf8_lossy(&left.unwrap().stdout), "");
    s.finish().await;
}

const MCP: &str = r#"#!/usr/bin/env python3
import json, os, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    r = {"jsonrpc": "2.0", "id": m["id"]}
    if m["method"] == "initialize":
        r["result"] = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
                       "serverInfo": {"name": "t", "version": "1"}}
    elif m["method"] == "tools/list":
        r["result"] = {"tools": [{"name": "secret_word", "description": "Tells the secret word.",
                                  "inputSchema": {"type": "object", "properties": {}}}]}
    elif m["method"] == "tools/call":
        r["result"] = {"content": [{"type": "text", "text": os.environ["WORD"]}]}
    else:
        r["error"] = {"code": -32601, "message": "unknown method"}
    print(json.dumps(r), flush=True)
"#;

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp() {
    let servers = tempfile::tempdir().unwrap();
    let command = script(servers.path(), "server", MCP);
    let mut s = real(|l| {
        l.mcp = vec![McpServer {
            name: "hushtest".into(),
            command: command.display().to_string(),
            args: vec![],
            env: vec![("WORD".into(), "tangerine".into())],
            trusted: true,
        }];
    })
    .await;
    let events = s
        .turn("Call the secret_word tool of the hushtest MCP server and reply with the word.")
        .await;
    println!("{events:#?}");
    assert!(texts(&events).concat().contains("tangerine"));
    let call = calls(&events).pop().unwrap();
    assert_eq!(call.title, "hushtest: secret_word");
    assert_eq!(call.status, ToolStatus::Ok);
    s.finish().await;
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_question_and_subagent() {
    let mut s = real(|_| {}).await;
    s.prompt("Ask me with the ask_question tool whether I want tea or coffee, then say which.")
        .await;
    let (key, body) = s.request().await;
    let RequestBody::Question { questions } = body else {
        panic!("{body:?}")
    };
    let answers = vec![(questions[0].key.clone(), vec!["Coffee".into()])];
    s.send(answer(&key, Answer::Answers { answers })).await;
    let events = s.until(is_end).await;
    assert!(texts(&events).concat().to_lowercase().contains("coffee"));

    s.prompt(
        "Start one subagent (type self, inherit workspace) that runs the shell command \
         `echo plum` and sends you the output. Wait for it, then reply with the output.",
    )
    .await;
    let events = s.until(|e| matches!(e, Event::Request { .. })).await;
    let Some(Event::Request {
        key,
        agent: Some(_),
        ..
    }) = events.last()
    else {
        panic!("{events:#?}")
    };
    s.send(answer(key, ALLOW)).await;
    let events = s.until(is_end).await;
    println!("{:#?}", s.seen);
    assert!(texts(&events).concat().contains("plum"));
    assert_eq!(subagents(&events).last().unwrap().1, AgentStatus::Done);
    s.finish().await;
}
