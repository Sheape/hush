use super::{decode::mcp_call, *};
use crate::{McpServer, testing::*};
use hush_core::{
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::{CostBasis, Tokens},
};
use proptest::prelude::*;
use serde_json::{Value, json};

// ---- fixtures ----

fn exit(code: Option<i32>, stderr: &str, stopped: bool) -> Exit {
    Exit {
        code,
        stderr: stderr.into(),
        stopped,
    }
}

/// Decode `lines` as one turn and wrap it into a whole session.
fn replay_lines(lines: &[Value], decoder: &mut Decoder, exit: Exit) -> Vec<Event> {
    let ready = Event::Ready {
        session: None,
        model: None,
    };
    let mut events = vec![ready, Event::TurnStarted];
    events.extend(lines.iter().flat_map(|l| decoder.decode(l)));
    events.extend(decoder.end(exit));
    events.push(Event::Closed { error: None });
    check_contract(&events);
    events
}

fn decoder() -> Decoder {
    Decoder::new(1, None, None, Some(true))
}

fn replay(name: &str, exit: Exit) -> Vec<Event> {
    let lines = fixture(&format!("freehand/{name}.ndjson"));
    replay_lines(&lines, &mut decoder(), exit)
}

fn ok() -> Exit {
    exit(Some(0), "", false)
}

fn outcome(events: &[Event]) -> &TurnOutcome {
    let mut ends = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome),
        _ => None,
    });
    ends.next_back().expect("a turn ended")
}

/// The last state of every tool call, in order.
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

fn notices(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Item {
                body: ItemBody::Notice { text, .. },
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Tokens and millionths of a dollar of every usage event.
fn usage(events: &[Event]) -> Vec<(&str, Tokens, Option<u64>)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Usage {
                key, tokens, cost, ..
            } => {
                assert!(cost.is_none_or(|c| c.basis == CostBasis::Reported));
                Some((key.as_str(), *tokens, cost.map(|c| c.micro_usd)))
            }
            _ => None,
        })
        .collect()
}

fn tokens(input: u64, output: u64) -> Tokens {
    Tokens {
        input,
        output,
        ..Tokens::default()
    }
}

#[test]
fn text_turn() {
    let events = replay("text_turn", ok());
    assert_eq!(texts(&events), ["hello from freehand"]);
    assert_eq!(*outcome(&events), TurnOutcome::Completed);
    assert_eq!(
        usage(&events),
        [("turn1/gpt-6-luna", tokens(577, 8), Some(62))]
    );
    assert!(events.contains(&Event::Ready {
        session: Some("20261225-104802-2cce8f".into()),
        model: None,
    }));
}

#[test]
fn a_resumed_turn_counts_only_the_difference() {
    let mut first = decoder();
    replay_lines(&fixture("freehand/text_turn.ndjson"), &mut first, ok());
    let mut second = Decoder::new(2, None, first.totals, None);
    let events = replay_lines(&fixture("freehand/resume_turn.ndjson"), &mut second, ok());
    assert_eq!(texts(&events), ["hello from freehand"]);
    assert_eq!(
        usage(&events),
        [("turn2/gpt-6-luna", tokens(653, 8), Some(69))]
    );
}

#[test]
fn unknown_earlier_totals_are_not_charged_to_this_turn() {
    let lines = fixture("freehand/resume_turn.ndjson");
    let mut decoder = decoder();
    let events = replay_lines(&lines, &mut decoder, ok());
    assert_eq!(usage(&events), []);
    assert_eq!(notices(&events).len(), 1);
    assert!(decoder.totals.is_some(), "the next turn can subtract");
}

#[test]
fn tool_turn() {
    let events = replay("tool_turn", ok());
    let [call] = &tools(&events)[..] else {
        panic!("one call")
    };
    assert_eq!(call.class, ToolClass::Command);
    assert_eq!(
        call.title,
        r"printf 'alpha\nbeta\n' > notes.txt && wc -l notes.txt"
    );
    assert_eq!(call.output, "       2 notes.txt");
    assert_eq!((call.status, call.exit_code), (ToolStatus::Ok, Some(0)));
    assert_eq!(texts(&events), ["2"]);
    assert_eq!(
        usage(&events),
        [("turn1/gpt-6-luna", tokens(1307, 45), Some(153))]
    );
}

#[test]
fn mcp_calls_are_shown_as_such() {
    let events = replay("mcp_tool_call", ok());
    let [list, add] = &tools(&events)[..] else {
        panic!("two calls")
    };
    assert_eq!(
        (list.class, list.title.as_str()),
        (ToolClass::Mcp, "probe: list tools")
    );
    assert_eq!((add.class, add.name.as_str()), (ToolClass::Mcp, "add"));
    assert_eq!(add.title, r#"probe: add {"a":19,"b":23}"#);
    assert_eq!(add.input["arguments"], json!({"a": 19, "b": 23}));
    assert_eq!((add.output.as_str(), add.status), ("42", ToolStatus::Ok));
    assert_eq!(texts(&events), ["42"]);
}

#[test]
fn interrupts_close_what_was_open() {
    let events = replay("interrupt_sigint_text", exit(Some(130), "", true));
    let count: Vec<String> = (1..=13).map(|n| format!("{n}\n")).collect();
    assert_eq!(texts(&events), [count.concat()]);
    assert_eq!(*outcome(&events), TurnOutcome::Interrupted);

    for (name, code) in [
        ("interrupt_sigint_tool", Some(130)),
        ("interrupt_sigterm_tool", None),
    ] {
        let events = replay(name, exit(code, "", true));
        assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
        assert_eq!(*outcome(&events), TurnOutcome::Interrupted);
        assert_eq!(usage(&events), []);
    }
}

#[test]
fn usage_of_an_interrupted_turn_appears_in_the_next() {
    let mut first = decoder();
    let lines = fixture("freehand/interrupt_sigint_tool.ndjson");
    replay_lines(&lines, &mut first, exit(Some(130), "", true));
    let mut second = Decoder::new(2, None, first.totals, None);
    let events = replay_lines(&fixture("freehand/resume_turn.ndjson"), &mut second, ok());
    assert_eq!(usage(&events)[0].1, tokens(1230, 16));
}

#[test]
fn failures_say_why() {
    let failed = |message: &str| TurnOutcome::Failed {
        message: message.into(),
    };
    let events = replay("error_bad_model", exit(Some(1), "", false));
    assert_eq!(
        *outcome(&events),
        failed(
            "api.openai.com answered HTTP 400: The 'gpt-0-nonexistent' model is not supported when \
             using Codex with a ChatGPT account."
        )
    );
    assert_eq!(usage(&events), []);

    let traceback = "Traceback (most recent call last):\n  File \"x.py\", line 1, in run\n\
                     freehand.runtime.agent.SessionBusy: session 2026 is already running in \
                     another Freehand process";
    let events = replay("error_session_busy", exit(Some(1), traceback, false));
    assert_eq!(
        *outcome(&events),
        failed("session 2026 is already running in another Freehand process")
    );

    let stderr = "No single session matches 'x' (see `freehand sessions --all`).";
    let events = replay_lines(&[], &mut decoder(), exit(Some(2), stderr, false));
    assert_eq!(*outcome(&events), failed(stderr));
    let events = replay_lines(&[], &mut decoder(), exit(None, "", false));
    assert_eq!(
        *outcome(&events),
        failed("Freehand was killed before it finished.")
    );
}

#[test]
fn stop_reasons() {
    let result = |status: &str| {
        let line = json!({"type": "result", "status": status, "summary": "because"});
        outcome(&replay_lines(&[line], &mut decoder(), ok())).clone()
    };
    let message = || "because".to_string();
    assert_eq!(result("replied"), TurnOutcome::Completed);
    assert_eq!(
        result("stopped_usage_limit"),
        TurnOutcome::LimitReached { message: message() }
    );
    // These exit with 0.
    for status in ["context_full", "stopped_refusal", "a_new_one"] {
        assert_eq!(result(status), TurnOutcome::Failed { message: message() });
    }
}

#[test]
fn a_retry_drops_the_text_sent_so_far() {
    let retry = json!({"type": "retry", "reason": "HTTP 502", "status": 502, "wait_s": 5.0,
                       "attempt": 1, "max_retries": 4, "layer": "http"});
    let offline = json!({"type": "retry", "reason": "x", "waiting_for_network": true});
    let text = |t: &str| json!({"type": "text", "delta": t});
    let lines = [
        json!({"type": "model_call", "turn": 1}),
        json!({"type": "reasoning", "delta": "hm"}),
        text("Hel"),
        retry,
        offline,
        json!({"type": "model_call", "turn": 1}),
        text("Hel"),
        text("lo"),
    ];
    let events = replay_lines(&lines, &mut decoder(), ok());
    assert_eq!(texts(&events), ["Hello"]);
    let notices = notices(&events);
    assert_eq!(
        notices[0],
        "The model request failed (HTTP 502). Trying again in 5 s, attempt 1 of 4."
    );
    assert!(notices[1].starts_with("No connection."));
}

#[test]
fn unhappy_tool_results() {
    let run = |result: &str| {
        let lines = [
            json!({"type": "tool_start", "name": "bash", "args": {"command": "x"}}),
            json!({"type": "tool_end", "name": "bash", "result": result}),
        ];
        let call = tools(&replay_lines(&lines, &mut decoder(), ok())).remove(0);
        (call.output, call.exit_code, call.status)
    };
    assert_eq!(
        run("a\nb\n[exit 2, 0.1s]"),
        ("a\nb".into(), Some(2), ToolStatus::Failed)
    );
    assert_eq!(
        run("[exit 0, 0.1s]"),
        (String::new(), Some(0), ToolStatus::Ok)
    );
    let killed = "a\n[killed after 5s timeout]";
    assert_eq!(run(killed), (killed.into(), None, ToolStatus::Failed));
    let blocked = "bash: blocked by hook: no";
    assert_eq!(run(blocked), (blocked.into(), None, ToolStatus::Declined));
}

#[test]
fn an_untrusted_folder_is_mentioned() {
    let line = "This folder is not trusted, so its AGENTS.md and project skills are left out.";
    let events = replay("text_turn", exit(Some(0), line, false));
    assert_eq!(notices(&events), [line]);
}

#[test]
fn only_a_lone_mcp_command_counts_as_mcp() {
    let call = |command: &str| mcp_call(command).map(|c| (c.server, c.tool, c.arguments));
    let add = |arguments: Value| Some(("probe".into(), "add".into(), arguments));

    let long =
        "FREEHAND_HOME='/a b/c' '/x y/freehand' mcp call --timeout 300 probe add '{\"a\": 1}'";
    assert_eq!(call(long), add(json!({"a": 1})));
    assert_eq!(
        call(r#"freehand mcp call probe add "{\"a\": \"x\ny\"}""#),
        add(json!({"a": "x\ny"})),
    );
    let heredoc = "freehand mcp call probe add - <<'EOF'\n{\"a\": \"$5\"}\nEOF";
    assert_eq!(call(heredoc), add(json!({"a": "$5"})));
    assert_eq!(call("freehand mcp call probe add"), add(json!({})));

    for hidden in [
        "freehand mcp call probe add '{}' && rm -rf x",
        "freehand mcp call probe add '{}'\nrm -rf x",
        "freehand mcp call probe add \"$(rm -rf x)\"",
        "freehand mcp call probe add - <<EOF\n$(rm -rf x)\nEOF",
        "freehand mcp call probe add - <<'EOF'\n{}\nEOF\nrm -rf x",
        "PATH=/evil freehand mcp call probe add '{}'",
        "freehand mcp add probe -- x",
        "freehand mcp call probe 'add",
        "echo freehand mcp call probe add",
        "",
    ] {
        assert_eq!(call(hidden), None, "{hidden}");
    }
}

// ---- command line, probe ----

fn spec(permission: Permission) -> AgentSpec {
    AgentSpec {
        harness: HarnessKind::Freehand,
        model: None,
        effort: None,
        permission,
    }
}

#[test]
fn command_line() {
    // Freehand has no permission flags; `Driver::turn` deals with permissions.
    let mut spec = spec(Permission::Full);
    assert_eq!(arguments(&spec, None), ["-p", "-", "--json"]);
    spec.model = Some("gpt-6-luna".into());
    spec.effort = Some(Effort::XHigh);
    assert_eq!(
        arguments(&spec, Some("20261225-104802-2cce8f")).join(" "),
        "--model gpt-6-luna --effort xhigh --resume 20261225-104802-2cce8f -p - --json"
    );
}

#[test]
fn quoting() {
    assert_eq!(quote("/a/b-c.d"), "/a/b-c.d");
    assert_eq!(quote("/it's = here"), r"'/it'\''s = here'");
    assert_eq!(quote("HOME=/a b"), "HOME='/a b'");
}

#[test]
fn status_never_reveals_the_email() {
    let plan = "Signed in with ChatGPT as dev@example.com\nUsing ChatGPT plan · Manage usage: x\n";
    let (auth, problem) = read_status(plan);
    let method = Some("ChatGPT plan".into());
    assert_eq!((auth, problem), (AuthState::SignedIn { method }, None));

    let no_plan = "Signed in with ChatGPT as dev@example.com\nPlan usage is not enabled for this \
                   sign-in; run `freehand login` again and allow it.";
    let seen = format!("{:?}", read_status(no_plan));
    assert!(
        !seen.contains("example") && seen.contains("may not use your plan"),
        "{seen}"
    );

    let out = "Not signed in with ChatGPT (`freehand login`).\n";
    assert_eq!(read_status(out).0, AuthState::SignedOut);
    let key = format!("{out}API key OPENAI_API_KEY: environment");
    assert!(matches!(read_status(&key).0, AuthState::SignedIn { .. }));
    assert_eq!(read_status("something new").0, AuthState::Unknown);
}

#[test]
fn models() {
    let models = read_models("gpt-6.1-terra  (GPT-6.1 Terra)\nclaude-x\n");
    let seen: Vec<_> = models.iter().map(|m| (&m.id[..], &m.label[..])).collect();
    assert_eq!(
        seen,
        [("gpt-6.1-terra", "GPT-6.1 Terra"), ("claude-x", "claude-x")]
    );
}

// ---- sessions against a fake Freehand ----

/// A shell script in place of `freehand`. `turn` is what it does for `-p`; the
/// arguments and prompt of each turn are appended to `log`.
struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new(turn: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let script = format!(
            r#"#!/bin/sh
trap 'exit 130' INT # Without this, a shell waiting for a command can miss it.
case "$1" in
  status) echo "Signed in with ChatGPT as dev@example.com"; echo "Using ChatGPT plan"
          echo "Provider of new sessions: openai-responses"; exit;;
  --version) echo "freehand 0.1.5"; exit;;
  models) echo "gpt-6-luna  (GPT-6-Luna)"; exit;;
  mcp) [ "$3" = bad ] && {{ echo "no such name" >&2; exit 2; }}
       echo "$FREEHAND_HOME $*" >> '{log}'; exit;;
esac
{{ echo "args $*"; cat; echo; }} >> '{log}'
{turn}
"#,
            log = log.display()
        );
        let program = dir.path().join("freehand");
        install(&program, &script);
        Self { dir }
    }

    fn launch(&self, permission: Permission) -> Launch {
        Launch {
            program: self.dir.path().join("freehand"),
            cwd: self.dir.path().into(),
            spec: spec(permission),
            resume: None,
            instructions: None,
            mcp: vec![],
            env: vec![],
            wrapper: vec![],
            scratch: self.dir.path().join("scratch"),
            helper: "/usr/bin/false".into(),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }
}

/// Prints a session line and a result with the given total of input tokens.
fn turn_script(resumed: bool, input: u64) -> String {
    format!(
        r#"echo '{{"type":"session","id":"s1","resumed":{resumed}}}'
echo '{{"type":"model_call","turn":1}}'
echo '{{"type":"result","status":"done","summary":"","model":"m","usage":{{"input_tokens":{input}}}}}'
"#
    )
}

async fn open(launch: Launch) -> Session {
    let harness = Freehand {
        stop_grace: Duration::from_millis(500),
    };
    harness.open(launch).await.unwrap()
}

async fn prompt(session: &Session, text: &str) {
    let command = Command::Prompt {
        text: text.into(),
        images: vec![],
    };
    session.commands.send(command).await.unwrap();
}

async fn turn(session: &mut Session, text: &str) -> Vec<Event> {
    prompt(session, text).await;
    collect(session, |e| matches!(e, Event::TurnEnded(_))).await
}

async fn close(session: &mut Session) -> Vec<Event> {
    session.commands.send(Command::Close).await.unwrap();
    collect(session, |e| matches!(e, Event::Closed { .. })).await
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[tokio::test]
async fn totals_and_instructions_survive_a_restart() {
    let script = format!(
        "case \"$*\" in\n*resume*)\n{};;\n*)\n{};;\nesac",
        turn_script(true, 150),
        turn_script(false, 100),
    );
    let fake = Fake::new(&script);
    let mut launch = fake.launch(Permission::Full);
    launch.instructions = Some("Be brief.".into());

    let mut session = open(launch.clone()).await;
    let mut events = turn(&mut session, "one").await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(usage(&events), [("turn1/m", tokens(100, 0), None)]);

    launch.resume = Some("s1".into());
    let mut session = open(launch.clone()).await;
    let mut events = turn(&mut session, "two").await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(usage(&events), [("turn2/m", tokens(50, 0), None)]);

    let log = fake.log();
    let (first, second) = log.split_once("args --resume s1 -p - --json\n").unwrap();
    assert!(first.contains("Be brief.") && first.contains("one"));
    assert_eq!(second.trim(), "two", "instructions are sent once");

    launch.instructions = Some("Be thorough.".into());
    turn(&mut open(launch).await, "three").await;
    assert!(fake.log().contains("Be thorough."), "changed ones are sent");
}

#[tokio::test]
async fn set_model_applies_to_the_next_turn() {
    let fake = Fake::new(&turn_script(false, 1));
    let mut session = open(fake.launch(Permission::Full)).await;
    turn(&mut session, "one").await;
    let command = Command::SetModel {
        model: Some("gpt-6-sol".into()),
        effort: Some(Effort::Low),
    };
    session.commands.send(command).await.unwrap();
    turn(&mut session, "two").await;
    let expected = "args --model gpt-6-sol --effort low --resume s1 -p - --json";
    assert!(fake.log().contains(expected), "{}", fake.log());
}

#[tokio::test]
async fn permissions_it_cannot_honour() {
    let fake = Fake::new(&turn_script(false, 1));

    let mut session = open(fake.launch(Permission::Plan)).await;
    let mut events = turn(&mut session, "hi").await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert!(matches!(outcome(&events), TurnOutcome::Failed { .. }));
    assert_eq!(fake.log(), "", "nothing ran");

    for permission in [Permission::Ask, Permission::AcceptEdits] {
        let mut session = open(fake.launch(permission)).await;
        let events = turn(&mut session, "hi").await;
        let warned = events.iter().position(|e| {
            matches!(e, Event::Item { body: ItemBody::Notice { text, .. }, .. } if text == CANNOT_ASK)
        });
        let ran = events
            .iter()
            .position(|e| matches!(e, Event::Process { .. }));
        assert!(warned.unwrap() < ran.unwrap());
        assert_eq!(notices(&turn(&mut session, "again").await), [""; 0]);
    }

    let mut session = open(fake.launch(Permission::Full)).await;
    assert_eq!(notices(&turn(&mut session, "hi").await), [""; 0]);
}

#[tokio::test]
async fn mcp_servers_get_a_home_of_their_own() {
    let fake = Fake::new(&turn_script(false, 1));
    let mut launch = fake.launch(Permission::Full);
    launch.mcp = vec![McpServer {
        name: "hush".into(),
        command: "/bin/hush".into(),
        args: vec!["mcp".into(), "--x".into()],
        env: vec![("HUSH_TOKEN".into(), "s3cret".into())],
        trusted: true,
    }];
    let home = launch.scratch.join("freehand-mcp").display().to_string();
    turn(&mut open(launch.clone()).await, "hi").await;
    let log = fake.log();
    let added =
        format!("{home} mcp add --env HUSH_TOKEN=${{HUSH_MCP_0_0}} hush -- /bin/hush mcp --x\n");
    assert!(log.starts_with(&added), "{log}");
    let program = launch.program.display();
    let call = format!("FREEHAND_HOME={home} {program} mcp call SERVER TOOL");
    assert!(log.contains(&call), "{log}");
    assert!(!log.contains("s3cret"));

    launch.mcp[0].name = "bad".into();
    launch.mcp[0].env.clear();
    let error = Freehand::default().open(launch).await.unwrap_err();
    assert!(error.to_string().contains("no such name"), "{error}");
}

#[tokio::test]
async fn an_unanswered_interrupt_ends_the_whole_tree() {
    // Like Freehand, the fake starts its command in another process group.
    let fake = Fake::new(
        r#"trap '' INT TERM; set -m
echo '{"type":"session","id":"s1","resumed":false}'
sh -c 'sleep 60 & echo $! > orphan; sleep 60' &
echo $! > command
while [ ! -s orphan ]; do sleep 0.05; done
echo '{"type":"tool_start","name":"bash","args":{"command":"sleep 60"}}'
wait; wait; wait"#,
    );
    let mut session = open(fake.launch(Permission::Full)).await;
    prompt(&session, "hi").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Item { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::Closed { .. })).await);
    check_contract(&events);
    assert_eq!(*outcome(&events), TurnOutcome::Interrupted);
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
    assert!(matches!(
        events.last(),
        Some(Event::Closed { error: Some(_) })
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    for name in ["command", "orphan"] {
        let pid = std::fs::read_to_string(fake.dir.path().join(name)).unwrap();
        assert!(!alive(pid.trim().parse().unwrap()), "{name} survived");
    }
}

#[tokio::test]
async fn an_interrupt_keeps_the_session_and_close_ends_it() {
    let fake = Fake::new(
        // The trap could take the signal just before `exec` and lose it.
        r#"trap - INT
echo '{"type":"session","id":"s1","resumed":false}'
echo '{"type":"text","delta":"a"}'
exec sleep 60"#,
    );
    let mut session = open(fake.launch(Permission::Full)).await;
    let streaming = |e: &Event| matches!(e, Event::Item { .. });
    prompt(&session, "one").await;
    let mut events = collect(&mut session, streaming).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    assert_eq!(*outcome(&events), TurnOutcome::Interrupted);

    prompt(&session, "two").await;
    events.extend(collect(&mut session, streaming).await);
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(*outcome(&events), TurnOutcome::Interrupted);
    assert_eq!(events.last(), Some(&Event::Closed { error: None }));
    assert!(fake.log().contains("args --resume s1"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["hi"], &["hang"])) {
        // Has no handler for SIGINT and starts no other process while it runs. Python while
        // it starts, and macOS's shell when a child exits, now and then lose the signal.
        let fake = Fake::new("");
        let script = format!(
            r#"#!/bin/sh
[ "$1" = status ] && echo "Signed in with ChatGPT as dev@example.com" && exit
while read -r line || [ -n "$line" ]; do last=$line; done
[ "$last" = hang ] && exec sleep 60
{}"#,
            turn_script(false, 1)
        );
        install(&fake.dir.path().join("freehand"), &script);
        // With the patience of real sessions, as nothing here refuses to stop.
        let launch = fake.launch(Permission::Full);
        let open = async { (Freehand::default().open(launch).await.unwrap(), ()) };
        converse(open, "m", rounds);
    }
}

#[tokio::test]
async fn a_crash_fails_the_turn_but_not_the_session() {
    let fake = Fake::new(
        r#"echo '{"type":"session","id":"s1","resumed":false}'
echo '{"type":"tool_start","name":"bash","args":{"command":"x"}}'
echo '{"type":"half'
kill -9 $$"#,
    );
    let mut session = open(fake.launch(Permission::Full)).await;
    let mut events = turn(&mut session, "one").await;
    assert_eq!(tools(&events)[0].status, ToolStatus::Cancelled);
    assert!(matches!(outcome(&events), TurnOutcome::Failed { .. }));
    events.extend(turn(&mut session, "two").await);
    events.extend(close(&mut session).await);
    check_contract(&events);
}

#[tokio::test]
async fn sigint_works_even_if_hush_ignores_it() {
    // SAFETY: only changes this process's disposition, which no other test relies on.
    let old = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    let fake = Fake::new("trap - INT; kill -INT $$; exit 7");
    let launch = fake.launch(Permission::Full);
    let mut process = JsonProcess::spawn(&launch, &["-p".into()]).unwrap();
    process.close_stdin();
    // SAFETY: as above.
    unsafe { libc::signal(libc::SIGINT, old) };
    assert_eq!(process.wait().await.0, None, "killed by the signal");
}

#[tokio::test]
async fn probe_reads_the_fake() {
    let fake = Fake::new("");
    let status = Freehand::default()
        .probe(&fake.dir.path().join("freehand"))
        .await;
    assert_eq!(status.version.as_deref(), Some("0.1.5"));
    assert_eq!(status.models.len(), 1);
    assert!(status.usable() && !format!("{status:?}").contains("example.com"));

    let missing = Freehand::default().probe(Path::new("/nope/freehand")).await;
    assert!(!missing.usable());
}

// ---- live ----

/// The Freehand sessions a test made, deleted for good at its end.
async fn delete(events: &[Event]) {
    let ids = events.iter().filter_map(|e| match e {
        Event::Ready {
            session: Some(id), ..
        } => Some(id.as_str()),
        _ => None,
    });
    let ids: std::collections::BTreeSet<&str> = ids.collect();
    assert!(!ids.is_empty());
    let program = crate::process::find("freehand", &crate::process::login_path().await).unwrap();
    for id in ids {
        let args = ["sessions", "rm", id, "-y"];
        let out = capture(&program, &args, Duration::from_secs(20)).await;
        assert_eq!(out.unwrap().code, Some(0), "{id} was not deleted");
    }
}

fn cheap(launch: &mut Launch) {
    launch.spec.model = Some("gpt-5.6-luna".into());
    launch.spec.effort = Some(Effort::Low);
    launch.spec.permission = Permission::Full;
}

#[tokio::test]
#[ignore = "asks the installed Freehand, spends nothing"]
async fn live_probe() {
    let path = crate::process::login_path().await;
    let program = crate::process::find("freehand", &path).unwrap();
    let status = Freehand::default().probe(&program).await;
    assert!(status.usable(), "{:?}", status.problem);
    assert!(status.models.iter().any(|m| m.id == "gpt-5.6-luna"));
    assert!(!format!("{status:?}").contains('@'));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_resume_and_interrupt() {
    let harness = Freehand::default();
    let (mut session, dir) = live(&harness, cheap).await;
    let mut events = turn(
        &mut session,
        "Remember the word plum. Reply with exactly: ready",
    )
    .await;
    assert_eq!(texts(&events), ["ready"]);

    // A second process of the same session, stopped while a command runs.
    let mark = "sleep 61.25";
    prompt(&session, &format!("Run exactly this bash command: {mark}")).await;
    let running = |e: &Event| {
        matches!(
            e,
            Event::Item {
                body: ItemBody::Tool(_),
                ..
            }
        )
    };
    events.extend(collect(&mut session, running).await);
    tokio::time::sleep(Duration::from_secs(1)).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, |e| matches!(e, Event::TurnEnded(_))).await);
    assert_eq!(*outcome(&events), TurnOutcome::Interrupted);
    let ps = std::process::Command::new("ps")
        .args(["-Ao", "args"])
        .output()
        .unwrap();
    let left = String::from_utf8_lossy(&ps.stdout)
        .lines()
        .any(|l| l == mark);
    assert!(!left, "the command survived");
    events.extend(close(&mut session).await);
    check_contract(&events);

    // hush restarted: a new hush session with the same scratch directory.
    let resume = events.iter().rev().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    let kept = Fake { dir };
    let mut launch = kept.launch(Permission::Full);
    launch.cwd = launch.cwd.join("repo");
    let path = crate::process::login_path().await;
    launch.program = crate::process::find("freehand", &path).unwrap();
    launch.resume = resume;
    cheap(&mut launch);
    let mut session = harness.open(launch).await.unwrap();
    let question = "Which word did I ask you to remember? Reply with that word only.";
    let mut resumed = turn(&mut session, question).await;
    resumed.extend(close(&mut session).await);
    check_contract(&resumed);
    delete(&resumed).await;
    assert_eq!(texts(&resumed), ["plum"]);
    println!("usage {:?} then {:?}", usage(&events), usage(&resumed));
    assert_eq!((usage(&events).len(), usage(&resumed).len()), (1, 1));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_mcp() {
    const SERVER: &str = r#"
import json, os, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    if m["method"] == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
             "serverInfo": {"name": "probe", "version": "1"}}
    elif m["method"] == "tools/list":
        r = {"tools": [{"name": "secret_word", "description": "Tell the secret word.",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    else:
        r = {"content": [{"type": "text", "text": os.environ.get("WORD", "unset")}]}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;
    let (mut session, _dir) = live(&Freehand::default(), |launch| {
        cheap(launch);
        launch.mcp = vec![McpServer {
            name: "probe".into(),
            command: "python3".into(),
            args: vec!["-c".into(), SERVER.into()],
            env: vec![("WORD".into(), "marzipan".into())],
            trusted: true,
        }];
    })
    .await;
    let ask = "Call the probe server's secret_word tool, then reply with the word only.";
    let mut events = turn(&mut session, ask).await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    delete(&events).await;
    assert_eq!(texts(&events).last().unwrap(), "marzipan");
    let calls = tools(&events);
    println!("{:?}", calls.iter().map(|c| &c.title).collect::<Vec<_>>());
    let called = |c: &ToolCall| c.class == ToolClass::Mcp && c.name == "secret_word";
    assert!(calls.iter().any(called), "{calls:#?}");
}
