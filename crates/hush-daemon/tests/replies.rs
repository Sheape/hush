mod support;

use hush_core::{
    ids::*,
    orchestration::Orchestration,
    transcript::{ItemBody, Reaction, ToolStatus},
};
use hush_harness::{Event, TurnOutcome};
use hush_protocol::{ErrorCode, Request, Response};
use std::sync::Arc;
use support::*;
use tokio::sync::{Notify, mpsc};

fn reply(agent: AgentId, head: ItemId, text: &str) -> Request {
    Request::ReplyTo {
        agent,
        head,
        text: text.into(),
        images: vec![],
    }
}

fn react(thread: ThreadId, item: ItemId, reaction: Reaction, active: bool) -> Request {
    Request::React {
        thread,
        item,
        reaction,
        active,
    }
}

async fn subscribe(world: &World, thread: ThreadId) {
    let Response::Transcript { transcript, .. } =
        world.call(Request::OpenThread { thread }).await.unwrap()
    else {
        panic!("expected a transcript");
    };
    world
        .seen
        .lock()
        .unwrap()
        .state
        .transcripts
        .insert(thread, transcript);
}

#[tokio::test]
async fn reactions_reach_open_clients_once_and_survive_restart() {
    let world = World::new(script(|turn| async move {
        let text = if turn.number == 0 {
            "Ready"
        } else {
            "Ready now"
        };
        turn.emit(Event::Item {
            key: "status".into(),
            agent: None,
            body: ItemBody::Text { text: text.into() },
            streaming: false,
        })
        .await;
        TurnOutcome::Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "Start")
        .await;
    world.settled().await;
    subscribe(&world, thread).await;
    let before = world.transcript(thread).await;
    let (prompt, answer) = (before[0].id, before[1].id);
    let start = world.seen.lock().unwrap().seq;
    for request in [
        react(thread, prompt, Reaction::Watching, true),
        react(thread, answer, Reaction::Thanks, true),
        react(thread, answer, Reaction::Like, true),
        react(thread, answer, Reaction::Thanks, true),
        react(thread, prompt, Reaction::Watching, false),
        react(thread, prompt, Reaction::Watching, false),
    ] {
        assert_eq!(world.call(request).await.unwrap(), Response::Done);
    }
    world.check_replica().await;
    assert_eq!(world.seen.lock().unwrap().seq, start + 4);
    let mut expected = before;
    expected[1].reactions = vec![Reaction::Like, Reaction::Thanks];
    assert_eq!(world.state().transcripts[&thread].items, expected);
    world.send(expected[0].agent, "Refresh").await;
    world.settled().await;
    let updated = world.transcript(thread).await;
    assert_eq!(updated[1].finished_message(), Some("Ready now"));
    assert_eq!(updated[1].reactions, expected[1].reactions);
    assert_eq!(updated[1].turn, expected[1].turn);
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { TurnOutcome::Completed })).await;
    assert_eq!(world.transcript(thread).await, updated);
    world.stop().await;
}

#[tokio::test]
async fn replies_wait_even_with_steering_and_keep_each_turn_with_its_head() {
    let mut capabilities = full();
    capabilities.steer = true;
    let release = Arc::new(Notify::new());
    let (sent, mut prompts) = mpsc::unbounded_channel();
    let script = script({
        let release = release.clone();
        move |turn| {
            let release = release.clone();
            sent.send(turn.prompt.clone()).unwrap();
            async move {
                match turn.number {
                    0 => {
                        turn.say(&format!("First line\nMore {}", "界".repeat(5000)))
                            .await;
                        release.notified().await;
                    }
                    1 => {
                        turn.call(None, "read", ToolStatus::Ok).await;
                        turn.emit(Event::Item {
                            key: turn.key("answer"),
                            agent: None,
                            body: ItemBody::Text {
                                text: "Partial".into(),
                            },
                            streaming: true,
                        })
                        .await;
                        release.notified().await;
                        turn.emit(Event::Delta {
                            key: turn.key("answer"),
                            text: " answer".into(),
                        })
                        .await;
                        return TurnOutcome::Failed {
                            message: "Out of time".into(),
                        };
                    }
                    _ => turn.say("Done").await,
                }
                TurnOutcome::Completed
            }
        }
    });
    let world = World::with(Arc::new(tempfile::tempdir().unwrap()), capabilities, script).await;
    let starting = world.starts.lock().await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "Main")
        .await;
    subscribe(&world, thread).await;
    drop(starting);
    let initial = world
        .until("finished message", |s| {
            let items = &s.transcripts[&thread].items;
            (items.len() == 2 && !items[1].streaming).then(|| items.clone())
        })
        .await;
    let agent = initial[0].agent;
    let (first, second) = (initial[1].id, initial[0].id);
    world.call(reply(agent, first, "Why?")).await.unwrap();
    world.call(reply(agent, second, "And this?")).await.unwrap();
    world.check_replica().await;
    let queued = &world.state().agents[&agent].queued;
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].reply_to, Some(first));
    assert_eq!(queued[0].user_text(), Some("Why?"));
    assert_eq!(world.transcript(thread).await, initial);
    release.notify_one();
    let open = world
        .until("streamed reply", |s| {
            s.transcripts[&thread]
                .items
                .iter()
                .find(|i| i.streaming)
                .cloned()
        })
        .await;
    assert_eq!(open.reply_to, Some(first));
    world.send(agent, "Back to work").await;
    world.check_replica().await;
    assert_eq!(world.state().agents[&agent].queued.len(), 2);
    release.notify_one();
    world.settled().await;
    let items = world.transcript(thread).await;
    assert_eq!(world.state().transcripts[&thread].items, items);
    assert_eq!(&items[..2], initial);
    assert_eq!(items.len(), 10);
    assert!(
        items[2..6]
            .iter()
            .all(|i| i.reply_to == Some(first) && i.turn == open.turn)
    );
    assert_eq!(items[2].finished_message(), Some("Why?"));
    assert_eq!(items[4].finished_message(), Some("Partial answer"));
    assert!(matches!(items[5].body, ItemBody::Notice { .. }));
    assert!(items[6..8].iter().all(|i| i.reply_to == Some(second)));
    assert_eq!(items[6].finished_message(), Some("And this?"));
    assert!(items[8..].iter().all(|i| i.reply_to.is_none()));
    assert_eq!(prompts.try_recv().unwrap(), "Main");
    let quoted = prompts.try_recv().unwrap();
    assert!(quoted.contains("> First line\n> More 界") && quoted.ends_with("Why?"));
    assert!(quoted.len() < 5000);
    let quoted = prompts.try_recv().unwrap();
    assert!(quoted.contains("> Main") && quoted.ends_with("And this?"));
    assert_eq!(prompts.try_recv().unwrap(), "Back to work");
    world.stop().await;
}

#[tokio::test]
async fn only_finished_messages_in_this_thread_are_targets_and_replies_cannot_nest() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "Busy" {
            turn.call(None, "read", ToolStatus::Ok).await;
            turn.emit(Event::Item {
                key: turn.key("answer"),
                agent: None,
                body: ItemBody::Text {
                    text: "Writing".into(),
                },
                streaming: true,
            })
            .await;
            std::future::pending::<()>().await;
        }
        turn.say("Finished").await;
        TurnOutcome::Completed
    }))
    .await;
    let solo = Orchestration::Solo { agent: claude() };
    let thread = world.thread(solo.clone(), "Start").await;
    world.settled().await;
    let head = world.transcript(thread).await[1].id;
    let agent = world.state().threads[&thread].lead;
    world.call(reply(agent, head, "Explain")).await.unwrap();
    world.settled().await;
    let child = world.transcript(thread).await[3].id;
    world
        .call(react(thread, child, Reaction::Love, true))
        .await
        .unwrap();
    assert_eq!(
        world
            .call(reply(agent, child, "Nested"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    let starting = world.starts.lock().await;
    let busy = world.thread(solo, "Busy").await;
    let other = world
        .until("busy agent", |s| s.threads.get(&busy).map(|t| t.lead))
        .await;
    subscribe(&world, busy).await;
    drop(starting);
    let items = world
        .until("unfinished message", |s| {
            let items = &s.transcripts[&busy].items;
            items.iter().any(|i| i.streaming).then(|| items.clone())
        })
        .await;
    for (target, error) in [
        (head, ErrorCode::NotFound),
        (items[1].id, ErrorCode::Invalid),
        (items[2].id, ErrorCode::Invalid),
    ] {
        for request in [
            reply(other, target, "Why?"),
            react(busy, target, Reaction::Like, true),
        ] {
            assert_eq!(world.call(request).await.unwrap_err().code, error);
        }
    }
    assert_eq!(world.transcript(busy).await, items);
    world.stop().await;
}

#[tokio::test]
async fn replying_with_an_image_does_not_restart_a_finished_pipeline() {
    let world = World::new(script(|turn| async move {
        turn.say("Finished").await;
        TurnOutcome::Completed
    }))
    .await;
    let stages = ["Plan", "Build"]
        .map(|name| hush_core::orchestration::Stage {
            name: name.into(),
            instructions: name.into(),
            agent: claude(),
        })
        .into();
    let thread = world
        .thread(Orchestration::Pipeline { stages }, "Ship")
        .await;
    world.settled().await;
    let main = world.transcript(thread).await;
    let head = main.last().unwrap().id;
    let agent = world.state().threads[&thread].lead;
    world
        .call(Request::ReplyTo {
            agent,
            head,
            text: String::new(),
            images: vec![hush_protocol::ImageUpload {
                mime: "image/png".into(),
                base64: "iVBORw0KGgo=".into(),
            }],
        })
        .await
        .unwrap();
    world.settled().await;
    let items = world.transcript(thread).await;
    let [prompt, answer] = &items[main.len()..] else {
        panic!("only one reply turn expected")
    };
    assert_eq!(&items[..main.len()], main);
    assert_eq!(prompt.agent, agent);
    assert_eq!(prompt.reply_to, Some(head));
    assert_eq!(answer.reply_to, Some(head));
    assert!(
        matches!(&prompt.body, ItemBody::Prompt { text, images, .. } if text.is_empty() && images.len() == 1)
    );
    world.stop().await;
}
