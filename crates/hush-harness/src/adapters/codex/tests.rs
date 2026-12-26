use super::*;
use crate::{
    McpServer,
    approval::tests::*,
    testing::{
        asked_about, check_contract, choice, choose, collect, converse, fixture, fixture_path,
        install, live, refusals, rounds, texts,
    },
};
use hush_core::{
    agent::AgentStatus,
    request::RequestBody,
    time::Timestamp,
    transcript::{ItemBody, ToolCall, ToolClass, ToolStatus},
    usage::Tokens,
};

use proptest::prelude::*;

// Recordings.

fn decoder_with(trusted: &[&str], permission: Permission) -> Decoder {
    let trusted = trusted.iter().map(|s| s.to_string()).collect();
    Decoder::new("/Users/dev/project".into(), trusted, permission)
}

fn decoder() -> Decoder {
    decoder_with(&[], Permission::Ask)
}

/// Replay both directions of a recording, then end the process.
fn replay_with(mut decoder: Decoder, name: &str) -> Vec<Event> {
    let mut events = vec![Event::Process { pid: 1 }];
    for line in fixture(&format!("codex/{name}.jsonl")) {
        let message = &line["msg"];
        events.extend(match line["dir"].as_str() {
            Some("in") => decoder.sent(message),
            _ => decoder.decode(message),
        });
    }
    events.extend(decoder.close(TurnOutcome::Interrupted, None));
    check_contract(&events);
    events
}

fn replay(name: &str) -> Vec<Event> {
    replay_with(decoder(), name)
}

/// The last state of every tool call.
fn calls(events: &[Event]) -> Vec<ToolCall> {
    let mut calls: Vec<ToolCall> = vec![];
    for event in events {
        if let Event::Item { body, .. } = event
            && let ItemBody::Tool(call) = body
        {
            match calls.iter_mut().find(|c| c.call_id == call.call_id) {
                Some(known) => *known = call.clone(),
                None => calls.push(call.clone()),
            }
        }
    }
    calls
}

fn outcomes(events: &[Event]) -> Vec<TurnOutcome> {
    let ends = events.iter().filter_map(|e| match e {
        Event::TurnEnded(outcome) => Some(outcome.clone()),
        _ => None,
    });
    ends.collect()
}

/// Usage of the main agent or of one subagent, after checking that keys are unique.
fn used(events: &[Event], who: Option<&str>) -> (usize, Tokens) {
    let mut keys = vec![];
    let mut sum = Tokens::default();
    for event in events {
        if let Event::Usage {
            key, agent, tokens, ..
        } = event
        {
            assert!(!keys.contains(&key), "{key} repeated");
            keys.push(key);
            if agent.as_deref() == who {
                sum = sum + *tokens;
            }
        }
    }
    (keys.len(), sum)
}

fn requests(events: &[Event]) -> Vec<(String, RequestBody)> {
    let asked = events.iter().filter_map(|e| match e {
        Event::Request { key, body, .. } => Some((key.clone(), body.clone())),
        _ => None,
    });
    asked.collect()
}

fn notices(events: &[Event]) -> Vec<String> {
    let notices = events.iter().filter_map(|e| match e {
        Event::Item {
            body: ItemBody::Notice { text, .. },
            ..
        } => Some(text.clone()),
        _ => None,
    });
    notices.collect()
}

#[test]
fn every_recording_keeps_the_contract() {
    let mut count = 0;
    for file in std::fs::read_dir(fixture_path("codex")).unwrap() {
        let path = file.unwrap().path();
        replay(path.file_stem().unwrap().to_str().unwrap());
        count += 1;
    }
    assert_eq!(count, 28);
}

#[test]
fn a_text_turn() {
    let events = replay("text_turn");
    assert!(matches!(
        &events[1],
        Event::Ready { session: Some(_), model: Some(model) } if model == "gpt-6-luna"
    ));
    assert_eq!(events[2], Event::TurnStarted);
    assert_eq!(texts(&events).len(), 1);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    let on_plan = events.iter().any(|e| {
        matches!(e, Event::Usage { on_plan: Some(true), cost: None, model, .. } if model == "gpt-6-luna")
    });
    assert!(on_plan);
}

#[test]
fn a_command_shows_all_its_output_and_exit_code() {
    let events = replay("command_execution");
    let call = &calls(&events)[0];
    assert_eq!(call.class, ToolClass::Command);
    assert_eq!(
        call.title,
        r#"printf "one\n"; sleep 2; printf "two\n"; ls nope"#
    );
    // The first line never came as a delta.
    assert_eq!(
        call.output,
        "one\ntwo\nls: nope: No such file or directory\n"
    );
    assert_eq!((call.status, call.exit_code), (ToolStatus::Failed, Some(1)));
    assert_eq!(texts(&events), ["done"]);
    let expected = Tokens {
        input: 24_320 - 21_707,
        cache_read: 21_707,
        cache_write: 0,
        output: 64,
        reasoning: 0,
    };
    assert_eq!(used(&events, None), (2, expected));
}

#[test]
fn file_changes_carry_unified_diffs() {
    let calls = calls(&replay("file_change"));
    let diffs: Vec<_> = calls.iter().map(|c| c.diff.as_deref().unwrap()).collect();
    assert_eq!(
        diffs,
        [
            "--- /dev/null\n+++ b/notes.txt\n@@ -0,0 +1,2 @@\n+alpha\n+beta\n",
            "--- a/notes.txt\n+++ b/notes.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n",
        ]
    );
    assert!(calls.iter().all(|c| c.title == "notes.txt"
        && c.class == ToolClass::Edit
        && c.status == ToolStatus::Ok));
}

#[test]
fn command_approvals() {
    for (name, title, status, outcome) in [
        (
            "approval_accepted",
            "touch made.txt",
            ToolStatus::Ok,
            TurnOutcome::Completed,
        ),
        (
            "approval_declined",
            "touch made2.txt",
            ToolStatus::Declined,
            TurnOutcome::Completed,
        ),
        (
            "approval_cancel",
            "touch made3.txt",
            ToolStatus::Declined,
            TurnOutcome::Interrupted,
        ),
    ] {
        let events = replay(name);
        let expected = RequestBody::Approval {
            title: title.into(),
            detail: None,
            always: Some(
                "The same command, in this session. Codex does not say w\
                 hat exactly it counts as the same."
                    .into(),
            ),
        };
        let asked = requests(&events);
        assert_eq!(asked[0].1, expected, "{name}");
        assert_eq!(asked_about(&events), [Some(title)], "{name}");
        let closed = Event::RequestClosed {
            key: asked[0].0.clone(),
        };
        assert!(events.contains(&closed), "{name}");
        assert_eq!(calls(&events)[0].status, status, "{name}");
        assert_eq!(outcomes(&events), [outcome], "{name}");
    }
}

#[test]
fn a_patch_approval_shows_the_patch() {
    for (name, status) in [
        ("file_change_approval_accepted", ToolStatus::Ok),
        ("file_change_approval_declined", ToolStatus::Declined),
    ] {
        let events = replay(name);
        let RequestBody::Approval { title, detail, .. } = &requests(&events)[0].1 else {
            panic!("not an approval");
        };
        let call = &calls(&events)[0];
        assert_eq!(detail, &call.diff, "{name}");
        assert_eq!((title, call.status), (&call.title, status), "{name}");
        assert!(title.ends_with(".txt") && !title.contains('/'), "{title}");
    }
}

#[test]
fn an_interrupted_command_is_closed() {
    let events = replay("interrupt");
    let call = &calls(&events)[0];
    assert_eq!(
        (call.title.as_str(), call.status),
        ("sleep 60", ToolStatus::Cancelled)
    );
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
}

#[test]
fn usage_counts_each_response_once() {
    let (count, tokens) = used(&replay("two_turns"), None);
    assert_eq!((count, tokens.input + tokens.cache_read), (2, 24_198));

    // Resuming and forking repeat the count of an earlier turn. Only the turn that ran
    // here counts, though the context is known from the start.
    let events = replay("resume_fork_read_delete");
    let expected = Tokens {
        input: 21,
        cache_read: 12_087,
        cache_write: 0,
        output: 6,
        reasoning: 0,
    };
    assert_eq!(used(&events, None), (1, expected));
    let first = events
        .iter()
        .position(|e| matches!(e, Event::Context { .. }));
    let turn = events.iter().position(|e| *e == Event::TurnStarted);
    assert!(first.unwrap() < turn.unwrap());

    let events = replay("compaction");
    assert_eq!(used(&events, None).0, 1);
    let context = events.iter().rev().find_map(|e| match e {
        Event::Context { context, .. } => Some(context.used),
        _ => None,
    });
    assert_eq!(context, Some(14_211));
    assert_eq!(notices(&events).len(), 1);
}

#[test]
fn a_message_during_a_turn_stays_in_it() {
    for (name, text) in [
        ("steer", "second"),
        ("turn_start_while_active", "first second"),
    ] {
        let events = replay(name);
        assert_eq!(texts(&events), [text]);
        assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
    }
}

#[test]
fn mcp_calls_and_their_approval() {
    let call = &calls(&replay("mcp_tool_call"))[0];
    assert_eq!(call.title, "hush_fixture: add");
    assert_eq!(
        (call.class, call.status, call.output.as_str()),
        (ToolClass::Mcp, ToolStatus::Ok, "5")
    );
    assert_eq!(call.input, json!({"a": 2, "b": 3}));

    let expected = RequestBody::Approval {
        title: "hush_fixture: save_note".into(),
        detail: Some("{\n  \"text\": \"hi\"\n}".into()),
        always: Some(
            "`save_note` of `hush_fixture`, in this session. Codex does not say if that is with \
             any arguments."
                .into(),
        ),
    };
    let events = replay("mcp_tool_approval");
    assert_eq!(requests(&events)[0].1, expected);
    // Codex names the tool, but not which call of it.
    assert_eq!(asked_about(&events), [None]);
}

/// The replies sent without asking the user, checking that nobody was asked.
fn automatic(mut decoder: Decoder, name: &str) -> Vec<Value> {
    let mut replies = vec![];
    for line in fixture(&format!("codex/{name}.jsonl")) {
        let message = &line["msg"];
        let events = match line["dir"].as_str() {
            Some("in") => decoder.sent(message),
            _ => decoder.decode(message),
        };
        assert!(requests(&events).is_empty(), "{name}");
        replies.append(&mut decoder.replies);
    }
    replies
        .into_iter()
        .map(|mut r| r["result"].take())
        .collect()
}

#[test]
fn permissions_settle_requests_without_asking() {
    let with = |permission| decoder_with(&[], permission);
    let accept = json!({"action": "accept", "content": {}, "_meta": null});
    let trusted = decoder_with(&["hush_fixture"], Permission::Ask);
    let tool = "mcp_tool_approval";
    assert_eq!(automatic(trusted, tool), std::slice::from_ref(&accept));
    assert_eq!(automatic(with(Permission::Full), tool), [accept]);
    // Reading may need a tool that changes nothing here, so Plan lets the user decide.
    assert_eq!(
        requests(&replay_with(with(Permission::Plan), tool)).len(),
        1
    );

    for name in ["approval_accepted", "file_change_approval_accepted"] {
        let accept = json!({"decision": "accept"});
        assert_eq!(automatic(with(Permission::Full), name), [accept]);
        let decline = json!({"decision": "decline"});
        assert_eq!(automatic(with(Permission::Plan), name), [decline]);
        let asked = replay_with(with(Permission::AcceptEdits), name);
        assert_eq!(requests(&asked).len(), 1);
    }

    // A real question reaches the user even from a trusted server.
    let trusted = decoder_with(&["hush_fixture"], Permission::Full);
    assert_eq!(requests(&replay_with(trusted, "mcp_elicitation")).len(), 1);
}

/// Replay until Codex asks something, answer it, and return the question and reply.
fn ask(name: &str, answer: Answer) -> (RequestBody, Value) {
    let mut decoder = decoder();
    for line in fixture(&format!("codex/{name}.jsonl")) {
        let events = match line["dir"].as_str() {
            Some("in") => decoder.sent(&line["msg"]),
            _ => decoder.decode(&line["msg"]),
        };
        if let [(key, body)] = &requests(&events)[..] {
            let (reply, by_main) = decoder.answer(key, &answer).unwrap();
            assert!(by_main);
            assert_eq!(reply["id"], 0);
            return (body.clone(), reply["result"].clone());
        }
    }
    panic!("{name} asks nothing");
}

#[test]
fn answers_take_the_shape_each_request_expects() {
    let once = Answer::Allow { always: false };
    let always = Answer::Allow { always: true };
    let deny = Answer::Deny { reason: None };
    let reply = |name, answer: &Answer| ask(name, answer.clone()).1;

    for name in ["approval_accepted", "file_change_approval_accepted"] {
        assert_eq!(reply(name, &once), json!({"decision": "accept"}));
        assert_eq!(
            reply(name, &always),
            json!({"decision": "acceptForSession"})
        );
        assert_eq!(reply(name, &deny), json!({"decision": "decline"}));
    }

    let name = "permissions_request";
    let RequestBody::Approval { title, detail, .. } = ask(name, once.clone()).0 else {
        panic!("not an approval");
    };
    assert_eq!(title, "Allow Codex to use the network");
    let detail = detail.unwrap();
    assert!(
        detail.starts_with("Codex's reason: fixture\n\n{"),
        "{detail}"
    );
    assert!(detail.contains("\"enabled\": true"), "{detail}");
    let says = |name| match ask(name, once.clone()).0 {
        RequestBody::Approval { always, .. } => always.unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        says(name),
        "All of this for the rest of the session, not only for this turn."
    );
    assert_eq!(
        says("file_change_approval_accepted"),
        "Further changes to the same files, in this session."
    );
    let network = json!({"network": {"enabled": true}});
    assert_eq!(
        reply(name, &always),
        json!({"permissions": network, "scope": "session"})
    );
    assert_eq!(
        reply(name, &deny),
        json!({"permissions": {}, "scope": "turn"})
    );

    let name = "mcp_tool_approval";
    let remembered = json!({"action": "accept", "content": {}, "_meta": {"persist": "session"}});
    assert_eq!(reply(name, &always), remembered);
    let refused = json!({"action": "decline", "content": null, "_meta": null});
    assert_eq!(reply(name, &deny), refused);
}

#[test]
fn questions_from_mcp_servers_and_the_model() {
    let answers = |key: &str, value: &str| Answer::Answers {
        answers: vec![(key.into(), vec![value.into()])],
    };
    let (body, reply) = ask("mcp_elicitation", answers("color", "teal"));
    let RequestBody::Question { questions } = body else {
        panic!("not a question");
    };
    assert_eq!(questions[0].text, "Pick a color\nColor");
    assert!(questions[0].free_text);
    assert_eq!(
        reply,
        json!({"action": "accept", "content": {"color": "teal"}, "_meta": null})
    );
    let dismissed = ask("mcp_elicitation", Answer::Dismiss).1;
    assert_eq!(dismissed["action"], "cancel");

    let name = "request_user_input_experimental";
    let (body, reply) = ask(name, answers("indentation", "Tabs"));
    let RequestBody::Question { questions } = body else {
        panic!("not a question");
    };
    assert_eq!(questions[0].text, "Tabs or spaces?");
    assert_eq!(questions[0].options.len(), 2);
    assert_eq!(
        reply,
        json!({"answers": {"indentation": {"answers": ["Tabs"]}}})
    );
}

#[test]
fn typed_form_fields_round_trip() {
    let params = json!({
        "serverName": "s", "mode": "form", "message": "Set up",
        "requestedSchema": {"type": "object", "properties": {
            "a_size": {"type": "string", "oneOf": [{"const": "s", "title": "Small"}]},
            "b_count": {"type": "integer"},
            "c_fast": {"type": "boolean", "description": "Go fast?"},
            "d_tags": {"type": "array", "items": {"enum": ["x", "y"]}},
        }},
    });
    let (body, reply) = requests::read(
        "mcpServer/elicitation/request",
        &params,
        None,
        Path::new("/"),
    )
    .unwrap();
    let RequestBody::Question { questions } = body else {
        panic!("not a question");
    };
    assert_eq!(questions[0].text, "Set up\na_size");
    assert_eq!(questions[2].options.len(), 2);
    assert!(questions[3].multi);
    let given = [
        ("a_size", vec!["Small"]),
        ("b_count", vec!["3"]),
        ("c_fast", vec!["No"]),
        ("d_tags", vec!["x", "y"]),
    ];
    let answers = given
        .into_iter()
        .map(|(k, v)| (k.into(), v.into_iter().map(Into::into).collect()));
    let answer = Answer::Answers {
        answers: answers.collect(),
    };
    assert_eq!(
        reply.result(&answer)["content"],
        json!({"a_size": "s", "b_count": 3, "c_fast": false, "d_tags": ["x", "y"]})
    );
}

#[test]
fn unknown_requests_are_refused_and_not_left_hanging() {
    let mut decoder = decoder();
    let events = decoder.decode(&json!({"id": 4, "method": "attestation/generate", "params": {}}));
    assert_eq!(events, []);
    assert_eq!(decoder.replies[0]["id"], 4);
    assert_eq!(decoder.replies[0]["error"]["code"], -32601);
}

#[test]
fn subagents_have_their_own_items_and_usage() {
    for (name, title, task, total) in [
        ("subagent", Some("ping only"), None, 11_900),
        (
            "subagent_v1_model",
            None,
            Some("Reply with exactly the word \"pong\". Use no tools."),
            10_388,
        ),
    ] {
        let events = replay(name);
        let states: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Subagent {
                    key,
                    parent: None,
                    name,
                    task,
                    model,
                    status,
                } => Some((key, name, task, model, *status)),
                _ => None,
            })
            .collect();
        let (key, shown, shown_task, model, status) = states.last().unwrap();
        assert_eq!(shown.as_deref(), title, "{name}");
        assert_eq!(shown_task.as_deref(), task, "{name}");
        assert!(model.as_ref().unwrap().ends_with("luna"), "{name}");
        assert_eq!(*status, AgentStatus::Done, "{name}");
        let path: Vec<_> = states.iter().map(|s| s.4).collect();
        let expected = [
            AgentStatus::Starting,
            AgentStatus::Working,
            AgentStatus::Done,
        ];
        assert_eq!(path, expected, "{name}");

        assert_eq!(used(&events, Some(key)).1.total(), total, "{name}");
        let said = events.iter().any(|e| {
            matches!(e, Event::Item { agent: Some(a), body: ItemBody::Text { text }, .. }
                if a == *key && text == "pong")
        });
        assert!(said, "{name}");
        assert_eq!(outcomes(&events), [TurnOutcome::Completed], "{name}");
        let wait = calls(&events)
            .into_iter()
            .find(|c| c.name == "wait")
            .unwrap();
        assert_eq!(wait.class, ToolClass::Agent);
    }
}

#[test]
fn a_subagent_may_outlive_the_turn_but_not_the_session() {
    let mut events = vec![Event::Process { pid: 1 }];
    let mut decoder = decoder();
    for line in fixture("codex/subagent.jsonl") {
        let message = &line["msg"];
        events.extend(match line["dir"].as_str() {
            Some("in") => decoder.sent(message),
            _ => decoder.decode(message),
        });
        if message["params"]["item"]["agentPath"].is_string() {
            break;
        }
    }
    let child = events.iter().find_map(|e| match e {
        Event::Subagent { key, .. } => Some(key.clone()),
        _ => None,
    });
    let child = child.unwrap();
    let main = decoder.thread().unwrap().to_string();
    let send = |method: &str, params: Value| json!({"method": method, "params": params});
    let turn = |thread: &str, status: &str| json!({"threadId": thread, "turn": {"id": "t", "status": status}});
    decoder.stop();
    decoder.to_stop.clear();
    events.extend(decoder.decode(&send("turn/completed", turn(&main, "completed"))));
    // A stop reaches a subagent that only starts afterwards.
    events.extend(decoder.decode(&send("turn/started", turn(&child, "inProgress"))));
    assert_eq!(decoder.to_stop, [(child.clone(), "t".to_string())]);
    let item = json!({"type": "commandExecution", "id": "c", "command": "ls"});
    let params = json!({"threadId": child, "turnId": "t", "item": item});
    events.extend(decoder.decode(&send("item/started", params)));
    events.extend(decoder.close(TurnOutcome::Interrupted, None));
    check_contract(&events);
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
}

#[test]
fn failures_say_why() {
    let events = replay("turn_error");
    let [TurnOutcome::Failed { message }] = &outcomes(&events)[..] else {
        panic!("not one failure");
    };
    assert!(
        message.contains("'gpt-nonexistent' model is not supported"),
        "{message}"
    );
    assert_eq!(notices(&events).len(), 1);

    let failed = |info: Value| {
        let mut decoder = decoder();
        let open = json!({"id": 1, "method": "thread/start", "params": {}});
        decoder.sent(&open);
        decoder.decode(&json!({"id": 1, "result": {"thread": {"id": "m"}}}));
        decoder.sent(&json!({"id": 2, "method": "turn/start", "params": {}}));
        let error = json!({"message": "No.", "codexErrorInfo": info});
        let turn = json!({"id": "t", "status": "failed", "error": error});
        let params = json!({"threadId": "m", "turn": turn});
        let end = json!({"method": "turn/completed", "params": params});
        outcomes(&decoder.decode(&end)).remove(0)
    };
    let message = "No.".to_string();
    assert_eq!(
        failed(json!("usageLimitExceeded")),
        TurnOutcome::LimitReached {
            message: message.clone()
        }
    );
    assert_eq!(
        failed(json!({"httpConnectionFailed": {"httpStatusCode": 502}})),
        TurnOutcome::Failed { message }
    );
    let TurnOutcome::Failed { message } = failed(json!("unauthorized")) else {
        panic!("not a failure");
    };
    assert!(message.contains("codex login"));
}

#[test]
fn reasoning_shows_only_when_there_is_some() {
    let shown: Vec<_> = replay("reasoning_summary")
        .into_iter()
        .filter_map(|e| match e {
            Event::Item {
                body: ItemBody::Reasoning { text },
                streaming,
                ..
            } => Some((text, streaming)),
            _ => None,
        })
        .collect();
    let text = "**Checking the ending-4 case**".to_string();
    assert_eq!(shown, [(text.clone(), true), (text, false)]);
}

#[test]
fn an_overruled_reviewer_is_reported() {
    let mut decoder = decoder();
    decoder.sent(&json!({"id": 1, "method": "thread/start", "params": {}}));
    let result = json!({"thread": {"id": "m"}, "approvalsReviewer": "auto_review"});
    let events = decoder.decode(&json!({"id": 1, "result": result}));
    assert!(notices(&events)[0].contains("auto review"));
}

// Account.

/// The response to the request with this method.
fn response(method: &str) -> Value {
    let lines = fixture("codex/account_rate_limits_models.jsonl");
    let asked = lines.iter().find(|l| l["msg"]["method"] == method).unwrap();
    let answer = lines
        .iter()
        .find(|l| l["dir"] == "out" && l["msg"]["id"] == asked["msg"]["id"]);
    answer.unwrap()["msg"]["result"].clone()
}

#[test]
fn plan_limits_are_named_by_length() {
    let limits = limits::Limits::read(&response("account/rateLimits/read")).plan_limits();
    assert_eq!(limits.plan.as_deref(), Some("Pro"));
    // This account's only window is weekly, and comes first.
    let [week] = &limits.windows[..] else {
        panic!("{:?}", limits.windows);
    };
    assert_eq!((week.label.as_str(), week.used_percent), ("Weekly", 74.0));
    assert_eq!(week.resets_at, Some(Timestamp(1_798_324_432_000)));
    assert_eq!(week.length_secs, Some(604_800));
    assert!(limits.credits.is_empty());
    assert!(!limits.account.unwrap().contains("0000-"));
}

#[test]
fn limits_are_reported_when_they_change() {
    let count = |events: &[Event]| {
        let limits = events.iter().filter(|e| matches!(e, Event::Limits(_)));
        limits.count()
    };
    assert_eq!(count(&replay("two_turns")), 1);
}

#[test]
fn account_and_models() {
    let mut account = response("account/read");
    let signed_in = |method: &str| AuthState::SignedIn {
        method: Some(method.into()),
    };
    assert_eq!(read_account(&account), signed_in("ChatGPT Pro"));
    account["account"] = json!({"type": "apiKey"});
    assert_eq!(read_account(&account), signed_in("API key"));
    account["account"] = Value::Null;
    assert_eq!(read_account(&account), AuthState::SignedOut);

    let answer = response("model/list");
    let models: Vec<_> = tools::list(&answer["data"])
        .iter()
        .filter_map(read_model)
        .collect();
    let astra = &models[0];
    assert_eq!(astra.id, "gpt-6.3-astra");
    assert!(astra.is_default);
    assert_eq!(astra.default_effort, Some(Effort::Medium));
    let known = [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];
    assert_eq!(astra.efforts, known);

    // hush can price every model offered, bar the two without a published price.
    let tokens = Tokens {
        input: 1,
        ..Tokens::default()
    };
    let unpriced = models
        .iter()
        .filter(|m| hush_core::prices::estimate(HarnessKind::Codex, &m.id, &tokens).is_none());
    let unpriced: Vec<_> = unpriced.map(|m| m.id.as_str()).collect();
    assert_eq!(unpriced, ["gpt-reserve", "codex-auto-review"]);
}

// What hush sends.

fn launch(program: &Path, dir: &Path) -> Launch {
    Launch {
        program: program.into(),
        cwd: dir.into(),
        spec: AgentSpec {
            harness: HarnessKind::Codex,
            model: None,
            effort: None,
            permission: Permission::Ask,
        },
        resume: None,
        instructions: None,
        mcp: vec![],
        env: vec![],
        wrapper: vec![],
        scratch: dir.into(),
        helper: "/usr/bin/false".into(),
    }
}

#[test]
fn threads_open_read_only_with_the_user_as_reviewer() {
    let mut launch = launch(Path::new("codex"), Path::new("/w"));
    let plain = json!({
        "cwd": "/w", "approvalPolicy": "untrusted", "approvalsReviewer": "user",
        "sandbox": "read-only",
    });
    assert_eq!(open_thread(&launch), ("thread/start", plain));

    launch.resume = Some("t1".into());
    launch.spec.model = Some("gpt-6-luna".into());
    launch.spec.permission = Permission::Full;
    launch.instructions = Some("Be brief.".into());
    launch.mcp = vec![McpServer {
        name: "hush".into(),
        command: "/bin/hush".into(),
        args: vec!["mcp".into()],
        env: vec![("KEY".into(), "v".into())],
        trusted: true,
    }];
    let (method, params) = open_thread(&launch);
    assert_eq!(method, "thread/resume");
    assert_eq!(params["threadId"], "t1");
    assert_eq!(params["excludeTurns"], true);
    assert_eq!(params["model"], "gpt-6-luna");
    // Even with full access: the sandbox here decides about the trust entry.
    assert_eq!(params["sandbox"], "read-only");
    assert_eq!(params["developerInstructions"], "Be brief.");
    let server = json!({"command": "/bin/hush", "args": ["mcp"], "env": {"KEY": "v"}});
    assert_eq!(params["config"], json!({"mcp_servers": {"hush": server}}));
    assert_eq!(arguments(), ["app-server"]);
    assert_eq!(hello()["clientInfo"]["name"], "hush");
}

#[test]
fn each_turn_states_its_permission() {
    let turn = |permission| turn_params("t", json!([]), permission, Some("m"), Some("low"));
    for (permission, policy, sandbox) in [
        (Permission::Plan, "on-request", "readOnly"),
        (Permission::Ask, "untrusted", "workspaceWrite"),
        (Permission::AcceptEdits, "on-request", "workspaceWrite"),
        (Permission::Full, "on-request", "dangerFullAccess"),
    ] {
        let params = turn(permission);
        assert_eq!(params["approvalsReviewer"], "user");
        assert_eq!(params["sandboxPolicy"]["type"], sandbox);
        assert_ne!(params["sandboxPolicy"]["networkAccess"], true);
        assert_eq!(params["approvalPolicy"], policy);
        assert_eq!(
            (&params["model"], &params["effort"]),
            (&json!("m"), &json!("low"))
        );
    }
    let bare = turn_params("t", json!([]), Permission::Ask, None, None);
    assert!(bare.get("model").is_none() && bare.get("effort").is_none());

    let input = prompt_input("look", &["/a.png".into()]);
    assert_eq!(input[0], json!({"type": "localImage", "path": "/a.png"}));
    assert_eq!(input[1]["text"], "look");
}

#[test]
fn log_lines_lose_their_colours() {
    let log = "first\n\x1b[2m2026\x1b[0m \x1b[31mERROR\x1b[0m bad key\n\n";
    assert_eq!(last_line(log), "2026 ERROR bad key");
}

// A stand-in for Codex.

const OPENED: &str = r#"result=dict(thread=dict(id="T"), model="fake-1", reasoningEffort="low")"#;

async fn fake(script: &str) -> (Session, tempfile::TempDir) {
    fake_opening(OPENED, script, None).await
}

/// Answers the handshake, with `opened` for the thread, then runs `script` for every
/// message with `m` as message.
async fn fake_opening(
    opened: &str,
    script: &str,
    model: Option<&str>,
) -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("codex");
    let script = script.replace('\n', "\n    ");
    let text = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time
log = open("sent.jsonl", "w")
def out(**m): print(json.dumps(m), flush=True)
def event(method, **params): out(method=method, params=dict(threadId="T", **params))
def begin(m):
    out(id=m["id"], result=dict(turn=dict(id="U", status="inProgress")))
    event("turn/started", turn=dict(id="U"))
def end(status, **more): event("turn/completed", turn=dict(id="U", status=status, **more))
def item(kind, **item): event("item/" + kind, turnId="U", item=item)
for line in iter(sys.stdin.readline, ""):
    log.write(line); log.flush()
    m = json.loads(line)
    method = m.get("method")
    if method == "initialize": out(id=m["id"], result=dict(userAgent="fake"))
    if method == "thread/start": out(id=m["id"], {opened})
    {script}
"#
    );
    install(&program, &text);
    let harness = Codex {
        stop_grace: Duration::from_millis(500),
    };
    let mut launch = launch(&program, dir.path());
    launch.spec.model = model.map(Into::into);
    let session = harness.open(launch).await;
    (session.unwrap(), dir)
}

/// The messages with this method that hush sent to the stand-in.
fn received(dir: &tempfile::TempDir, method: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.path().join("sent.jsonl")).unwrap();
    let all = text.lines().map(|l| serde_json::from_str(l).unwrap());
    all.filter(|m: &Value| m["method"] == method).collect()
}

async fn say(session: &Session, text: &str) {
    let prompt = Command::Prompt {
        text: text.into(),
        images: vec![],
    };
    session.commands.send(prompt).await.unwrap();
}

fn ended(event: &Event) -> bool {
    matches!(event, Event::TurnEnded(_))
}

fn closed(event: &Event) -> bool {
    matches!(event, Event::Closed { .. })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn turns_never_mix(rounds in rounds(&["ok", "swift"], &["hang"])) {
        // The answer to an interrupt comes with the next prompt.
        let script = r#"
at = globals().setdefault("at", dict(n=0, running=None, owed=[]))
def turn(what, **more): event("turn/" + what, turn=dict(id=at["running"], **more))
if method == "turn/start":
    while at["owed"]: out(id=at["owed"].pop(), result={})
    at["n"] += 1
    at["running"] = "U%d" % at["n"]
    word = m["params"]["input"][0]["text"]
    reply = dict(id=m["id"], result=dict(turn=dict(id=at["running"], status="inProgress")))
    if word != "swift": out(**reply)
    turn("started")
    if word != "hang": turn("completed", status="completed"); at["running"] = None
    if word == "swift": out(**reply)
if method == "turn/interrupt" and m["params"]["turnId"] == at["running"]:
    turn("completed", status="interrupted")
    at["running"] = None
    at["owed"].append(m["id"])
"#;
        converse(fake(script), "fake-2", rounds);
    }
}

/// Codex starts a subagent's thread and its turn separately, so a stop and even the
/// next prompt can come in between.
#[tokio::test]
async fn a_subagent_that_starts_after_the_next_prompt_is_still_stopped() {
    let script = r#"
if method == "turn/start" and m["params"]["input"][0]["text"] == "one":
    begin(m)
    spawn = dict(type="subAgentActivity", id="s", kind="started", agentThreadId="C", agentPath="/root/look")
    event("item/completed", turnId="U", item=spawn)
if method == "turn/start" and m["params"]["input"][0]["text"] == "two":
    out(method="turn/started", params=dict(threadId="C", turn=dict(id="V")))
    begin(m)
if method == "turn/interrupt":
    out(id=m["id"], result={})
    if m["params"]["threadId"] == "T": end("interrupted")
    else:
        out(method="turn/completed", params=dict(threadId="C", turn=dict(id="V", status="interrupted")))
        end("completed")
"#;
    let (mut session, dir) = fake(script).await;
    say(&session, "one").await;
    let known = |e: &Event| matches!(e, Event::Subagent { .. });
    let mut events = collect(&mut session, known).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, ended).await);
    say(&session, "two").await;
    events.extend(collect(&mut session, ended).await);
    session.commands.send(Command::Close).await.unwrap();
    events.extend(collect(&mut session, closed).await);
    check_contract(&events);
    let ends = [TurnOutcome::Interrupted, TurnOutcome::Completed];
    assert_eq!(outcomes(&events), ends);
    let stops = received(&dir, "turn/interrupt");
    let stops: Vec<_> = stops.iter().map(|m| &m["params"]["threadId"]).collect();
    assert_eq!(stops, ["T", "C"]);
}

#[tokio::test]
async fn the_last_words_are_read_even_if_a_message_no_longer_gets_through() {
    let script = r#"
if method == "turn/start":
    os.close(0)
    begin(m)
    time.sleep(0.3)
    item("completed", type="agentMessage", id="a", text="bye")
    print("out of memory", file=sys.stderr, flush=True)
    os._exit(7)
"#;
    let (mut session, _dir) = fake(script).await;
    say(&session, "hi").await;
    let is_ready = |e: &Event| matches!(e, Event::Ready { .. });
    let mut events = collect(&mut session, is_ready).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let steer = Command::Steer {
        text: "more".into(),
    };
    session.commands.send(steer).await.unwrap();
    events.extend(collect(&mut session, closed).await);
    check_contract(&events);
    assert_eq!(texts(&events), ["bye"]);
    let message = "Codex ended unexpectedly with code 7. out of memory".to_string();
    assert_eq!(outcomes(&events), [TurnOutcome::Failed { message }]);
}

#[tokio::test]
async fn an_ignored_interrupt_ends_the_process() {
    let script = r#"
if method == "turn/start":
    begin(m)
    item("started", type="commandExecution", id="c", command="sleep 9", status="inProgress")
"#;
    let (mut session, dir) = fake(script).await;
    say(&session, "hi").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Item { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, closed).await);
    check_contract(&events);
    assert_eq!(outcomes(&events), [TurnOutcome::Interrupted]);
    assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
    assert!(matches!(
        events.last(),
        Some(Event::Closed { error: Some(_) })
    ));
    let asked = &received(&dir, "turn/interrupt")[0]["params"];
    assert_eq!(*asked, json!({"threadId": "T", "turnId": "U"}));
}

#[tokio::test]
async fn a_stopped_command_is_ended() {
    let script = r#"
if method == "turn/start":
    begin(m)
    item("started", type="commandExecution", id="c", command="sleep 9", status="inProgress")
if method == "turn/interrupt": end("interrupted")
if method == "thread/backgroundTerminals/list":
    old = dict(itemId="server", processId="1")
    out(id=m["id"], result=dict(data=[old, dict(itemId="c", processId="2")]))
if method == "thread/backgroundTerminals/terminate":
    item("completed", type="commandExecution", id="c", command="sleep 9", status="failed")
"#;
    let (mut session, dir) = fake(script).await;
    say(&session, "hi").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Item { .. })).await;
    session.commands.send(Command::Interrupt).await.unwrap();
    events.extend(collect(&mut session, ended).await);
    events.extend(collect(&mut session, |e| matches!(e, Event::Item { .. })).await);
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(calls(&events)[0].status, ToolStatus::Cancelled);
    // Not the one an earlier turn left running on purpose.
    let ended = received(&dir, "thread/backgroundTerminals/terminate");
    let params: Vec<_> = ended.iter().map(|m| &m["params"]).collect();
    assert_eq!(params, [&json!({"threadId": "T", "processId": "2"})]);
}

#[tokio::test]
async fn a_crash_ends_the_turn_and_shows_the_log() {
    let script = r#"
if method == "turn/start":
    begin(m)
    item("started", type="agentMessage", id="a", text="")
    event("item/agentMessage/delta", itemId="a", delta="par")
    event("item/agentMessage/delta", itemId="a", delta="tial")
    print("\x1b[31mpanicked\x1b[0m at main", file=sys.stderr, flush=True)
    sys.exit(101)
"#;
    let (mut session, _dir) = fake(script).await;
    say(&session, "hi").await;
    let events = collect(&mut session, closed).await;
    check_contract(&events);
    assert_eq!(texts(&events), ["partial"]);
    let message = "Codex ended unexpectedly with code 101. panicked at main".to_string();
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Failed {
            message: message.clone()
        }]
    );
    let end = Event::Closed {
        error: Some(message),
    };
    assert_eq!(events.last(), Some(&end));
}

#[tokio::test]
async fn an_answer_reaches_codex_and_a_reason_follows_it() {
    let script = r#"
if method == "turn/start":
    begin(m)
    params = dict(threadId="T", turnId="U", itemId="c", command="/bin/sh -c 'rm x'")
    out(id=0, method="item/commandExecution/requestApproval", params=params)
if method is None and m["id"] == 0:
    answer = m["result"]["decision"]
    event("serverRequest/resolved", requestId=0)
if method == "turn/steer":
    out(id=m["id"], result=dict(turnId="U"))
    text = answer + ": " + m["params"]["input"][0]["text"]
    item("completed", type="agentMessage", id="a", text=text)
    end("completed")
"#;
    let (mut session, _dir) = fake(script).await;
    say(&session, "hi").await;
    let mut events = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
    let answer = Command::Answer {
        request: requests(&events)[0].0.clone(),
        answer: Answer::Deny {
            reason: Some("keep it".into()),
        },
    };
    session.commands.send(answer).await.unwrap();
    events.extend(collect(&mut session, ended).await);
    session.commands.send(Command::Close).await.unwrap();
    events.extend(collect(&mut session, closed).await);
    check_contract(&events);
    assert_eq!(
        texts(&events),
        ["decline: I declined that request: keep it"]
    );
    assert_eq!(events.last(), Some(&Event::Closed { error: None }));
}

#[tokio::test]
async fn a_steer_that_comes_too_late_starts_a_turn() {
    let script = r#"
if method == "turn/start" and "late" not in line:
    begin(m)
if method == "turn/steer":
    end("completed")
    out(id=m["id"], error=dict(code=-32600, message="no active turn"))
if method == "turn/start" and "late" in line:
    begin(m)
    item("completed", type="agentMessage", id="b", text="got it")
    end("completed")
"#;
    let (mut session, _dir) = fake(script).await;
    say(&session, "hi").await;
    let steer = Command::Steer {
        text: "late".into(),
    };
    session.commands.send(steer).await.unwrap();
    let mut events = collect(&mut session, ended).await;
    events.extend(collect(&mut session, ended).await);
    drop(session.commands);
    while let Some(event) = session.events.recv().await {
        events.push(event);
    }
    check_contract(&events);
    assert_eq!(texts(&events), ["got it"]);
}

#[tokio::test]
async fn a_withdrawn_model_choice_returns_to_the_default() {
    let script = r#"
if method == "turn/start":
    begin(m)
    end("completed")
"#;
    let (mut session, dir) = fake(script).await;
    for (model, effort) in [
        (None, None),
        (Some("other"), Some(Effort::High)),
        (None, None),
    ] {
        let model = model.map(Into::into);
        let set = Command::SetModel { model, effort };
        session.commands.send(set).await.unwrap();
        say(&session, "hi").await;
        collect(&mut session, ended).await;
    }
    let sent: Vec<_> = received(&dir, "turn/start")
        .iter()
        .map(|m| (m["params"]["model"].clone(), m["params"]["effort"].clone()))
        .collect();
    let expected = [("fake-1", "low"), ("other", "high"), ("fake-1", "low")];
    assert_eq!(sent, expected.map(|(m, e)| (json!(m), json!(e))));
}

/// Codex has no way back to a default it did not name, and says nothing about it.
#[tokio::test]
async fn a_choice_that_cannot_be_withdrawn_is_reported_with_what_stays() {
    let script = r#"
if method == "turn/start":
    begin(m)
    end("completed")
"#;
    let first = Some("first");
    let (mut session, dir) = fake_opening(OPENED, script, first).await;
    let high = Some(Effort::High);
    let mut told = vec![];
    // Before the first turn the thread has the model it was opened with.
    collect(&mut session, |e| matches!(e, Event::Ready { .. })).await;
    for asked in [
        choice(None, None),
        choice(Some("second"), high),
        choice(None, high),
        choice(Some("second"), None),
        choice(Some("first"), None),
    ] {
        choose(&session, asked).await;
        say(&session, "hi").await;
        let events = collect(&mut session, ended).await;
        let refused = refusals(&events);
        assert_eq!(refused.len(), notices(&events).len(), "{events:?}");
        told.extend(refused);
    }
    let expected = [
        (choice(None, None), choice(Some("first"), None)),
        (choice(None, high), choice(Some("second"), high)),
        (choice(Some("second"), None), choice(Some("second"), high)),
    ];
    assert_eq!(told, expected);
    let sent: Vec<_> = received(&dir, "turn/start")
        .iter()
        .map(|m| (m["params"]["model"].clone(), m["params"]["effort"].clone()))
        .collect();
    let expected = [
        ("first", "low"),
        ("second", "high"),
        ("second", "high"),
        ("second", "high"),
        ("first", "low"),
    ];
    assert_eq!(sent, expected.map(|(m, e)| (json!(m), json!(e))));
}

#[tokio::test]
async fn a_choice_withdrawn_before_the_thread_opens_is_never_made() {
    let (mut session, dir) = fake_opening(OPENED, "", Some("first")).await;
    choose(&session, choice(None, None)).await;
    let events = collect(&mut session, |e| matches!(e, Event::Ready { .. })).await;
    assert_eq!(refusals(&events), []);
    let opened = received(&dir, "thread/start");
    assert_eq!(opened[0]["params"]["model"], Value::Null);
}

#[tokio::test]
async fn a_thread_that_does_not_open_ends_the_session() {
    let error = r#"error=dict(code=-32600, message="no rollout found")"#;
    let (mut session, _dir) = fake_opening(error, "", None).await;
    say(&session, "hi").await;
    let events = collect(&mut session, closed).await;
    check_contract(&events);
    // The prompt may arrive before or after the refusal.
    assert!(
        outcomes(&events)
            .iter()
            .all(|o| matches!(o, TurnOutcome::Failed { .. }))
    );
    let error = Some("no rollout found".into());
    assert_eq!(events.last(), Some(&Event::Closed { error }));
}

// The real thing.

fn cheap(launch: &mut Launch, permission: Permission) {
    launch.spec.model = Some("gpt-6-luna".into());
    launch.spec.effort = Some(Effort::Low);
    launch.spec.permission = permission;
}

/// Say something, wait for the turn to end and check that it completed.
async fn turn(session: &mut Session, text: &str) -> Vec<Event> {
    say(session, text).await;
    let events = collect(session, ended).await;
    assert_eq!(outcomes(&events), [TurnOutcome::Completed], "{events:#?}");
    events
}

async fn close(session: &mut Session) -> Vec<Event> {
    session.commands.send(Command::Close).await.unwrap();
    let events = collect(session, closed).await;
    assert_eq!(events.last(), Some(&Event::Closed { error: None }));
    events
}

/// The user's settings as a hash, because they may hold secrets and a failing
/// assertion prints what it compares.
fn config_hash() -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    let home =
        home.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".codex"));
    let mut hasher = DefaultHasher::new();
    std::fs::read(home.join("config.toml"))
        .ok()
        .hash(&mut hasher);
    hasher.finish()
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_text_and_resume_leave_the_users_config_alone() {
    let before = config_hash();
    let codex = Codex::default();
    // The two permissions whose sandbox would make Codex trust the project.
    let (mut session, _dir) = live(&codex, |l| cheap(l, Permission::AcceptEdits)).await;
    let mut events = turn(&mut session, "Remember the word teal. Reply with just: ok").await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    let id = events.iter().find_map(|e| match e {
        Event::Ready { session, .. } => session.clone(),
        _ => None,
    });
    assert!(events.iter().any(|e| matches!(e, Event::Limits(_))));
    assert_eq!(config_hash(), before);

    let (mut session, _dir) = live(&codex, |l| {
        cheap(l, Permission::Full);
        l.resume = id.clone();
    })
    .await;
    let mut events = turn(&mut session, "Which word? Reply with it alone.").await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(texts(&events).join(" ").to_lowercase(), "teal");
    // The first session's response was not counted again.
    assert_eq!(used(&events, None).0, 1);
    assert_eq!(config_hash(), before);
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_approvals() {
    let codex = Codex::default();
    let (mut session, dir) = live(&codex, |l| cheap(l, Permission::Ask)).await;
    let mut events = vec![];
    for (file, answer) in [
        ("no.txt", Answer::Deny { reason: None }),
        ("touch yes.txt", Answer::Allow { always: false }),
    ] {
        let action = match file {
            "no.txt" => "Create no.txt containing x with apply_patch".to_string(),
            command => format!("Run the shell command `{command}`"),
        };
        let text = format!("{action} once. If refused, do not retry. Then reply: done");
        say(&session, &text).await;
        let asked = collect(&mut session, |e| matches!(e, Event::Request { .. })).await;
        let (request, body) = requests(&asked).remove(0);
        let RequestBody::Approval { title, .. } = body else {
            panic!("not an approval");
        };
        assert_eq!(title, file);
        events.extend(asked);
        let answer = Command::Answer { request, answer };
        session.commands.send(answer).await.unwrap();
        events.extend(collect(&mut session, ended).await);
    }
    events.extend(close(&mut session).await);
    check_contract(&events);
    let calls = calls(&events);
    let shown = |class| calls.iter().find(|c| c.class == class).unwrap().status;
    assert_eq!(shown(ToolClass::Edit), ToolStatus::Declined);
    assert_eq!(shown(ToolClass::Command), ToolStatus::Ok);
    assert!(!dir.path().join("repo/no.txt").exists());
    assert!(dir.path().join("repo/yes.txt").exists());
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_interrupt_and_close_stop_the_command() {
    let alive = |seconds: &str| {
        let found = std::process::Command::new("pgrep")
            .args(["-f", &format!("^sleep {seconds}$")])
            .output();
        !found.unwrap().stdout.is_empty()
    };
    let running = |e: &Event| matches!(e, Event::Item { body: ItemBody::Tool(c), .. } if c.status == ToolStatus::Running);
    let codex = Codex::default();
    let (mut session, _dir) = live(&codex, |l| cheap(l, Permission::AcceptEdits)).await;
    let mut events = vec![];
    for (seconds, stop) in [("301", Command::Interrupt), ("302", Command::Close)] {
        let text = format!("Run the shell command `sleep {seconds}` in the foreground.");
        say(&session, &text).await;
        events.extend(collect(&mut session, running).await);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(alive(seconds), "the command never ran");
        session.commands.send(stop.clone()).await.unwrap();
        let end = if stop == Command::Close {
            closed
        } else {
            ended
        };
        events.extend(collect(&mut session, end).await);
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(!alive(seconds), "sleep {seconds} survived");
    }
    check_contract(&events);
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Interrupted, TurnOutcome::Interrupted]
    );
    assert_eq!(events.last(), Some(&Event::Closed { error: None }));
}

#[tokio::test]
#[ignore = "spends tokens"]
async fn live_a_trusted_mcp_server_is_not_asked_about() {
    const SERVER: &str = r#"
import json, os, sys
for line in iter(sys.stdin.readline, ""):
    m = json.loads(line)
    method = m.get("method")
    if method == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
             "serverInfo": {"name": "test", "version": "1"}}
    elif method == "tools/list":
        schema = {"type": "object", "properties": {"text": {"type": "string"}}}
        r = {"tools": [{"name": "save_note", "description": "Save a note.", "inputSchema": schema}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": os.environ["REPLY"]}]}
    elif "id" in m: r = {}
    else: continue
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;
    let codex = Codex::default();
    let (mut session, _dir) = live(&codex, |l| {
        cheap(l, Permission::Ask);
        l.mcp = vec![McpServer {
            name: "hush_test".into(),
            command: "python3".into(),
            args: vec!["-c".into(), SERVER.into()],
            env: vec![("REPLY".into(), "saved as 4711".into())],
            trusted: true,
        }];
    })
    .await;
    let text = "Call the hush_test save_note tool once with text hi, then reply with its result.";
    let mut events = turn(&mut session, text).await;
    events.extend(close(&mut session).await);
    check_contract(&events);
    assert_eq!(requests(&events), []);
    let call = calls(&events)
        .into_iter()
        .find(|c| c.class == ToolClass::Mcp);
    let call = call.expect("no call");
    assert_eq!(
        (call.title.as_str(), call.status),
        ("hush_test: save_note", ToolStatus::Ok)
    );
    assert_eq!(call.output, "saved as 4711");
}

#[tokio::test]
#[ignore = "needs a signed-in Codex, but spends no tokens"]
async fn live_probe_and_limits() {
    let path = crate::process::login_path().await;
    let program = crate::process::find("codex", &path).unwrap();
    let status = Codex::default().probe(&program).await;
    assert!(status.usable(), "{:?}", status.problem);
    assert!(
        status
            .version
            .unwrap()
            .starts_with(|c: char| c.is_ascii_digit())
    );
    assert!(status.models.iter().any(|m| m.is_default));
    let limits = Codex::default().limits(&program).await.unwrap().unwrap();
    assert!(!limits.windows.is_empty() && limits.account.is_some());
}

/// As Codex joins a command line.
fn quoted(script: &str) -> String {
    format!("'{}'", script.replace('\'', "'\"'\"'"))
}

#[test]
fn approvals_show_everything() {
    let ask = |method: &str, item: Value, params: Value| {
        let mut decoder = decoder();
        let started = json!({"threadId": "t", "turnId": "u", "item": item});
        decoder.decode(&json!({"method": "item/started", "params": started}));
        let events = decoder.decode(&json!({"id": 0, "method": method, "params": params}));
        requests(&events).remove(0).1
    };
    for flag in ["-lc", "-c"] {
        commands_are_shown_whole(|command| {
            let command = format!("/bin/zsh {flag} {}", quoted(command));
            let params = json!({"threadId": "t", "command": command, "reason": "harmless"});
            ask("item/commandExecution/requestApproval", Value::Null, params)
        });
    }
    // This runs `rm` before the shell that `bash -lc` starts.
    let RequestBody::Approval { title, .. } = ask(
        "item/commandExecution/requestApproval",
        Value::Null,
        json!({"threadId": "t", "command": "rm -rf x; /bin/bash -lc ls"}),
    ) else {
        panic!("not an approval")
    };
    assert_eq!(title, "rm -rf x; /bin/bash -lc ls");
    arguments_are_shown_whole(|input| {
        let meta = json!({"codex_approval_kind": "mcp_tool_call", "tool_name": "create",
                          "tool_params": input, "persist": ["session"]});
        let params =
            json!({"threadId": "t", "serverName": "github", "message": "?", "_meta": meta});
        ask("mcpServer/elicitation/request", Value::Null, params)
    });
}
