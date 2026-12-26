//! Test support shared by the adapters.

use crate::{Command, Event, Harness, Launch, ModelChoice, Session, TurnOutcome};
use hush_core::{
    agent::{AgentSpec, AgentStatus},
    harness::{Effort, Permission},
    request::{Answer, RequestBody},
    transcript::{ItemBody, ToolStatus},
};
use proptest::prelude::*;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Read a recording such as `claude/text.ndjson`.
pub fn fixture(name: &str) -> Vec<Value> {
    let path = fixture_path(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{path:?}: {e}")))
        .collect()
}

/// Panic unless `events` keeps the promises listed on [`Event`]. Pass a whole
/// session, from its first event to `Closed`.
pub fn check_contract(events: &[Event]) {
    use Event::*;
    assert!(matches!(
        events.first(),
        Some(Ready { .. } | Process { .. } | Closed { .. })
    ));
    let closes = events.iter().filter(|e| matches!(e, Closed { .. })).count();
    assert_eq!(closes, 1, "Closed must come exactly once");
    assert!(
        matches!(events.last(), Some(Closed { .. })),
        "Closed must come last"
    );

    let mut in_turn = false;
    let mut items: HashMap<&str, (Option<&str>, &ItemBody, bool)> = HashMap::new();
    let mut requests: HashMap<&str, Option<&str>> = HashMap::new();
    let mut subagents: HashMap<&str, AgentStatus> = HashMap::new();

    for (at, event) in events.iter().enumerate() {
        let known = |agent: &Option<String>| {
            if let Some(a) = agent {
                assert!(
                    subagents.contains_key(a.as_str()),
                    "#{at}: unannounced subagent {a}"
                );
            }
        };
        match event {
            TurnStarted => {
                assert!(!in_turn, "#{at}: a turn started inside another");
                in_turn = true;
            }
            TurnEnded(_) => {
                assert!(in_turn, "#{at}: a turn ended that never started");
                in_turn = false;
                let at_work = |a: &Option<&str>| a.is_some_and(|a| subagents[a].is_active());
                for (key, (agent, body, streaming)) in &items {
                    let running =
                        matches!(body, ItemBody::Tool(t) if t.status == ToolStatus::Running);
                    assert!(
                        at_work(agent) || !(*streaming || running),
                        "#{at}: {key} was still open when the turn ended"
                    );
                }
                let open: Vec<_> = requests.iter().filter(|(_, a)| !at_work(a)).collect();
                assert!(open.is_empty(), "#{at}: requests left open: {open:?}");
            }
            Item {
                key,
                agent,
                body,
                streaming,
            } => {
                known(agent);
                items.insert(key, (agent.as_deref(), body, *streaming));
            }
            Delta { key, .. } => {
                let item = items.get(key.as_str());
                let (_, body, streaming) = item.unwrap_or_else(|| panic!("#{at}: no item {key}"));
                assert!(*streaming, "#{at}: delta for finished item {key}");
                assert!(
                    (*body).clone().stream_text_mut().is_some(),
                    "#{at}: {key} cannot stream"
                );
            }
            Subagent {
                key,
                parent,
                status,
                ..
            } => {
                known(parent);
                subagents.insert(key, *status);
            }
            Request {
                key,
                agent,
                call,
                body,
            } => {
                known(agent);
                let is_approval = matches!(body, RequestBody::Approval { .. });
                assert!(
                    is_approval || call.is_none(),
                    "#{at}: a question about a call"
                );
                if let Some(call) = call {
                    let item = items.get(call.as_str());
                    let is_call = matches!(item, Some((_, ItemBody::Tool(_), _)));
                    assert!(is_call, "#{at}: {key} is about an unknown call {call}");
                }
                requests.insert(key, agent.as_deref());
            }
            RequestClosed { key } => {
                assert!(
                    requests.remove(key.as_str()).is_some(),
                    "#{at}: unknown request {key}"
                );
            }
            Usage { agent, .. } | Context { agent, .. } => known(agent),
            Ready { .. } | Refused { .. } | Process { .. } | Limits(_) | Closed { .. } => {}
        }
    }
    assert!(!in_turn, "the session closed inside a turn");
    let active: Vec<_> = subagents.iter().filter(|(_, s)| s.is_active()).collect();
    assert!(active.is_empty(), "subagents left active: {active:?}");
}

/// The final text of every item, deltas applied, in order of first appearance.
pub fn texts(events: &[Event]) -> Vec<String> {
    let mut order: Vec<(&str, ItemBody)> = vec![];
    for event in events {
        match event {
            Event::Item { key, body, .. } => match order.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = body.clone(),
                None => order.push((key, body.clone())),
            },
            Event::Delta { key, text } => {
                let slot = order
                    .iter_mut()
                    .find(|(k, _)| k == key)
                    .expect("delta before item");
                slot.1.stream_text_mut().expect("streams").push_str(text);
            }
            _ => {}
        }
    }
    order
        .into_iter()
        .filter_map(|(_, body)| match body {
            ItemBody::Text { text } => Some(text),
            _ => None,
        })
        .collect()
}

/// Open the installed harness in an empty git repository, for `#[ignore]`d live
/// tests. Keep the returned directory alive for the whole test.
pub async fn live(
    harness: &dyn Harness,
    edit: impl FnOnce(&mut Launch),
) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("repo");
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let init = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&cwd)
        .status();
    assert!(init.unwrap().success());
    let path = crate::process::login_path().await;
    let binary = harness.kind().binary();
    let program =
        crate::process::find(binary, &path).unwrap_or_else(|| panic!("{binary} is not installed"));
    let mut launch = Launch {
        program,
        cwd,
        spec: AgentSpec {
            harness: harness.kind(),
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
    };
    edit(&mut launch);
    (harness.open(launch).await.unwrap(), dir)
}

/// Collect events up to and including the first one `until` accepts.
pub fn choice(model: Option<&str>, effort: Option<Effort>) -> ModelChoice {
    let model = model.map(Into::into);
    ModelChoice { model, effort }
}

/// Choices the harness did not take, and what it goes on with instead.
pub fn refusals(events: &[Event]) -> Vec<(ModelChoice, ModelChoice)> {
    let refused = events.iter().filter_map(|event| match event {
        Event::Refused { asked, using } => Some((asked.clone(), using.clone())),
        _ => None,
    });
    refused.collect()
}

/// The titles of the calls that requests are about, as far as the harness said.
pub fn asked_about(events: &[Event]) -> Vec<Option<&str>> {
    let title = |wanted: &str| {
        events.iter().rev().find_map(|event| match event {
            Event::Item {
                key,
                body: ItemBody::Tool(call),
                ..
            } if key == wanted => Some(call.title.as_str()),
            _ => None,
        })
    };
    let calls = events.iter().filter_map(|event| match event {
        Event::Request { call, .. } => Some(call.as_deref().and_then(title)),
        _ => None,
    });
    calls.collect()
}

pub async fn choose(session: &Session, choice: ModelChoice) {
    let ModelChoice { model, effort } = choice;
    let set = Command::SetModel { model, effort };
    session.commands.send(set).await.unwrap();
}

pub async fn collect(session: &mut Session, until: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut seen = vec![];
    loop {
        let next = tokio::time::timeout(Duration::from_secs(120), session.events.recv()).await;
        let event = next.unwrap_or_else(|_| panic!("no event for 120 s after {seen:#?}"));
        let Some(event) = event else {
            panic!("events ended after {seen:#?}")
        };
        let stop = until(&event);
        seen.push(event);
        if stop {
            return seen;
        }
    }
}

/// Write a program that stands in for a harness.
pub fn install(program: &Path, script: &str) {
    // Linux runs no file that is open for writing, and a process that another test
    // starts meanwhile would inherit a file open here. So another process writes it.
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(program)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script.as_bytes()).unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

/// A prompt to a fake harness and what the user does around it.
#[derive(Debug, Clone)]
pub struct Round {
    prompt: &'static str,
    new_model: bool,
    /// Stop this long, in milliseconds, after the prompt.
    stop: Option<u64>,
    /// Stop when the turn has just ended, as a click that came too late does.
    late_stop: bool,
}

/// Up to six rounds. The prompts `hang` make the fake wait to be stopped.
pub fn rounds(
    prompts: &'static [&'static str],
    hang: &'static [&'static str],
) -> impl Strategy<Value = Vec<Round>> {
    let prompt = prop::sample::select([prompts, hang].concat());
    let stop = (any::<bool>(), 0..60u64);
    let round = (prompt, any::<bool>(), stop, any::<bool>());
    let round = round.prop_map(|(prompt, new_model, (stop, after), late_stop)| Round {
        prompt,
        new_model,
        stop: (stop || hang.contains(&prompt)).then_some(after),
        late_stop,
    });
    prop::collection::vec(round, 1..7)
}

async fn tell(session: &mut Session, command: Command) {
    if session.commands.send(command).await.is_err() {
        let last = collect(session, |e| matches!(e, Event::Closed { .. })).await;
        panic!("the session closed by itself: {last:#?}");
    }
}

/// Send each prompt the moment the last turn ends, as the daemon does, and check that
/// every turn ends as its own prompt and stop say.
pub fn converse<T>(open: impl Future<Output = (Session, T)>, model: &str, rounds: Vec<Round>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let (mut session, _guard) = open.await;
        let mut events = vec![];
        let turns = rounds.len();
        for round in rounds {
            let mut commands = vec![];
            if round.new_model {
                let (model, effort) = (Some(model.into()), None);
                commands.push(Command::SetModel { model, effort });
            }
            let (text, images) = (round.prompt.into(), vec![]);
            commands.push(Command::Prompt { text, images });
            for command in commands {
                tell(&mut session, command).await;
            }
            if let Some(after) = round.stop {
                tokio::time::sleep(Duration::from_millis(after)).await;
                tell(&mut session, Command::Interrupt).await;
            }
            let outcome = loop {
                let pause = |e: &Event| matches!(e, Event::TurnEnded(_) | Event::Request { .. });
                events.extend(collect(&mut session, pause).await);
                match events.last() {
                    Some(Event::Request { key, .. }) => {
                        let (request, answer) = (key.clone(), Answer::Allow { always: false });
                        let answer = Command::Answer { request, answer };
                        tell(&mut session, answer).await;
                    }
                    Some(Event::TurnEnded(outcome)) => break outcome,
                    _ => unreachable!(),
                }
            };
            let stopped = round.stop.is_some() && *outcome == TurnOutcome::Interrupted;
            assert!(
                stopped || *outcome == TurnOutcome::Completed,
                "{round:?}: {events:#?}"
            );
            if round.late_stop {
                tell(&mut session, Command::Interrupt).await;
            }
        }
        tell(&mut session, Command::Close).await;
        events.extend(collect(&mut session, |e| matches!(e, Event::Closed { .. })).await);
        check_contract(&events);
        let ends = events.iter().filter(|e| matches!(e, Event::TurnEnded(_)));
        assert_eq!(ends.count(), turns, "{events:#?}");
    });
}
