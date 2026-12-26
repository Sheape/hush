mod support;

use hush_core::{
    agent::AgentStatus,
    event::Event,
    fleet::MachineLink,
    harness::Permission,
    ids::ThreadId,
    orchestration::Orchestration,
    time::Timestamp,
    watch::{Outcome, Watch, WatchKind, WatchSpec},
};
use hush_daemon::hub::Msg;
use hush_harness::TurnOutcome::{Completed, Failed};
use hush_protocol::{ErrorCode, Request, Response};
use hush_store::Store;
use support::{World, claude, fake_ssh, full, here, orchestrator, script};

fn spec() -> WatchSpec {
    WatchSpec {
        name: "Notes".into(),
        instruction: "Look for new notes".into(),
        every_minutes: 15,
        kind: WatchKind::Change,
    }
}

fn solo() -> Orchestration {
    let mut agent = claude();
    agent.permission = Permission::Ask;
    Orchestration::Solo { agent }
}

fn watch(world: &World, id: ThreadId) -> Watch {
    *world.state().threads[&id].watch.clone().unwrap()
}

async fn done(world: &World, request: Request) {
    assert_eq!(world.call(request).await.unwrap(), Response::Done);
    world.settled().await;
}

#[tokio::test]
async fn only_checks_make_readings_and_only_the_exact_marker_is_quiet() {
    let world = World::new(script(|t| async move {
        match t.number {
            1 => t.say("HUSH_UNCHANGED").await,
            2 => t.say("HUSH_UNCHANGED but a new note appeared").await,
            4 => t.say("HUSH_BLOCKED: Folder missing").await,
            5 => {
                return Failed {
                    message: "Unavailable".into(),
                };
            }
            6 => (),
            n => t.say(&format!("{n} — {}", "📖".repeat(300))).await,
        }
        Completed
    }))
    .await;
    let thread = world.thread(solo(), "Start").await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let set = |spec| Request::SetWatch {
        thread,
        spec: Some(spec),
    };
    let check = || Request::CheckWatch { thread };
    let before = Timestamp::now();
    done(&world, set(spec())).await;
    assert!(watch(&world, thread).next.0 >= before.0 + 900_000);
    assert_eq!(world.prompts(lead).await, ["Start"]);
    done(&world, check()).await;
    assert_eq!(watch(&world, thread).history[0].outcome, Outcome::Quiet);
    assert!(world.prompts(lead).await[1].contains(&spec().instruction));
    done(&world, check()).await;
    let previous = watch(&world, thread);
    assert_eq!(previous.history[0].outcome, Outcome::Changed);
    world.send(lead, "HUSH_UNCHANGED").await;
    world.settled().await;
    assert_eq!(watch(&world, thread), previous);
    for reason in ["Folder missing", "Unavailable", "The agent gave no answer."] {
        done(&world, check()).await;
        let w = watch(&world, thread);
        assert!(w.paused);
        assert_eq!(w.history[0].outcome, Outcome::Blocked);
        assert_eq!(w.history[0].summary, reason);
    }
    done(
        &world,
        set(WatchSpec {
            kind: WatchKind::Report,
            ..spec()
        }),
    )
    .await;
    for _ in 0..11 {
        done(&world, check()).await;
    }
    let w = watch(&world, thread);
    assert!(w.paused);
    assert_eq!(w.history.len(), 10);
    assert_eq!(w.history[0].outcome, Outcome::Report);
    assert!(w.history[0].summary.starts_with("17 —"));
    assert!(w.history[0].summary.chars().count() <= 180);
    assert_eq!(world.prompts(lead).await.len(), 18);
    assert_eq!(
        world.launches.lock().unwrap()[0].spec.permission,
        Permission::Ask
    );
    done(&world, Request::SetWatch { thread, spec: None }).await;
    assert_eq!(
        world.call(check()).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(world.prompts(lead).await.len(), 18);
    world.stop().await;
}

#[tokio::test]
async fn revalidate_before_running_and_never_restart_on_unarchive_or_retrust() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world.thread(solo(), "Start").await;
    let team = world
        .thread(orchestrator(Default::default()), "Start")
        .await;
    world.settled().await;
    let project = world.state().threads[&thread].project;
    let set = |thread, spec| Request::SetWatch {
        thread,
        spec: Some(spec),
    };
    for request in [
        set(team, spec()),
        set(
            thread,
            WatchSpec {
                every_minutes: 14,
                ..spec()
            },
        ),
        set(
            thread,
            WatchSpec {
                instruction: " ".into(),
                ..spec()
            },
        ),
        set(
            thread,
            WatchSpec {
                name: "".into(),
                ..spec()
            },
        ),
    ] {
        assert_eq!(
            world.call(request).await.unwrap_err().code,
            ErrorCode::Invalid
        );
    }
    done(&world, set(thread, spec())).await;
    let trust = |trusted| Request::UpdateProject {
        project,
        name: None,
        trusted: Some(trusted),
        archived: None,
    };
    let archive = |archived| Request::UpdateThread {
        thread,
        title: None,
        archived: Some(archived),
        links: None,
    };
    let resume = || Request::PauseWatch {
        thread,
        paused: false,
    };
    for (halt, undo) in [(trust(false), trust(true)), (archive(true), archive(false))] {
        done(&world, halt).await;
        for request in [
            resume(),
            set(thread, spec()),
            Request::CheckWatch { thread },
        ] {
            assert_eq!(
                world.call(request).await.unwrap_err().code,
                ErrorCode::Conflict
            );
        }
        done(&world, undo).await;
        assert!(watch(&world, thread).paused);
        done(&world, resume()).await;
    }
    done(&world, Request::StopThread { thread }).await;
    assert!(watch(&world, thread).paused);
    assert!(watch(&world, thread).history.is_empty());
    world.stop().await;
}

#[tokio::test]
async fn one_overdue_check_on_restart_then_pause_if_interrupted() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world.thread(solo(), "Start").await;
    world.settled().await;
    done(
        &world,
        Request::SetWatch {
            thread,
            spec: Some(spec()),
        },
    )
    .await;
    let lead = world.state().threads[&thread].lead;
    let dir = world.stop().await;
    {
        let db = dir.path().join("hush.db");
        fake_ssh::assert_inside(dir.path(), &db);
        let mut store = Store::open(db).unwrap();
        let mut state = store.snapshot().unwrap().1;
        let mut t = state.threads.remove(&thread).unwrap();
        t.watch.as_mut().unwrap().next = Timestamp(0);
        // Ticks must not start the machine sampler in this test.
        let mut machine = state.machines.remove(&here()).unwrap();
        machine.link = MachineLink::Daemon {
            address: "fixture".into(),
        };
        store
            .commit(vec![
                Event::Thread { thread: t },
                Event::Machine { machine },
            ])
            .unwrap();
    }
    let world = World::with(
        dir,
        full(),
        script(|t| async move {
            t.say("HUSH_UNCHANGED").await;
            Completed
        }),
    )
    .await;
    world.inbox.send(Msg::Tick).unwrap();
    world.settled().await;
    world.inbox.send(Msg::Tick).unwrap();
    world.settled().await;
    let w = watch(&world, thread);
    assert_eq!(w.history.len(), 1);
    assert_eq!(w.history[0].outcome, Outcome::Quiet);
    assert_eq!(w.next.0, w.history[0].at.0 + 900_000);
    assert_eq!(world.prompts(lead).await.len(), 2);
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| std::future::pending())).await;
    world.call(Request::CheckWatch { thread }).await.unwrap();
    world
        .until("check started", |s| {
            (s.agents[&lead].status == AgentStatus::Working).then_some(())
        })
        .await;
    for request in [
        Request::CheckWatch { thread },
        Request::SetWatch {
            thread,
            spec: Some(spec()),
        },
    ] {
        assert_eq!(world.call(request).await.unwrap_err().code, ErrorCode::Busy);
    }
    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    assert!(watch(&world, thread).paused);
    assert_eq!(world.state().agents[&lead].status, AgentStatus::Interrupted);
    assert!(world.launches.lock().unwrap().is_empty());
    world.stop().await;
}

#[tokio::test]
async fn a_message_does_not_steer_a_check_or_start_after_a_stop() {
    let mut capabilities = full();
    capabilities.steer = true;
    let dir = std::sync::Arc::new(tempfile::tempdir().unwrap());
    let world = World::with(
        dir,
        capabilities,
        script(|turn| async move {
            if turn.number == 1 {
                return std::future::pending().await;
            }
            Completed
        }),
    )
    .await;
    let thread = world.thread(solo(), "Start").await;
    world.settled().await;
    let agent = world.state().threads[&thread].lead;
    done(
        &world,
        Request::SetWatch {
            thread,
            spec: Some(spec()),
        },
    )
    .await;
    world.call(Request::CheckWatch { thread }).await.unwrap();
    world
        .until("check started", |s| {
            (s.agents[&agent].status == AgentStatus::Working).then_some(())
        })
        .await;
    world.send(agent, "Keep for later").await;
    done(&world, Request::Interrupt { agent }).await;
    let state = world.state();
    let w = watch(&world, thread);
    assert!(w.paused);
    assert_eq!(w.history[0].outcome, Outcome::Blocked);
    assert_eq!(state.agents[&agent].queued[0].text, "Keep for later");
    assert_eq!(world.prompts(agent).await.len(), 2);
    let busy = world
        .call(Request::CheckWatch { thread })
        .await
        .unwrap_err();
    assert_eq!(busy.code, ErrorCode::Busy);
    world.send(agent, "Continue").await;
    world.settled().await;
    assert_eq!(watch(&world, thread), w);
    world.stop().await;
}
