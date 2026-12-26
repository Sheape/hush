mod support;

use hush_core::{
    agent::{AgentOrigin, AgentSpec, AgentStatus},
    harness::{Effort, Permission},
    ids::AgentId,
    orchestration::{Member, Orchestration, SpawnLimits},
    transcript::ItemBody,
};
use hush_harness::{Event, TurnOutcome::Completed};
use hush_protocol::{ErrorCode, Request, Response};
use support::*;

fn handoff(parent: AgentId, worker: AgentSpec, task: &str) -> Request {
    Request::StartWorker {
        parent,
        worker,
        task: task.into(),
    }
}

async fn start(world: &World, request: Request) -> AgentId {
    match world.call(request).await {
        Ok(Response::Worker { agent }) => agent,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_handoff_selects_the_exact_spec_and_reports_to_its_parent() {
    let world = World::new(script(|turn| async move {
        if turn.launch.spec.harness == codex().harness {
            turn.say(&turn.prompt).await;
        }
        Completed
    }))
    .await;
    let chosen = AgentSpec {
        effort: Some(Effort::High),
        ..codex()
    };
    let mode = Orchestration::Orchestrator {
        lead: AgentSpec {
            permission: Permission::Plan,
            ..claude()
        },
        workers: vec![codex(), chosen.clone()],
        limits: SpawnLimits::default(),
    };
    let thread = world.thread(mode, "begin").await;
    world.settled().await;
    let parent = world.state().threads[&thread].lead;
    let task = "Check the parser.\nReport back.";
    let id = start(&world, handoff(parent, chosen.clone(), task)).await;
    world.settled().await;
    let state = world.state();
    let worker = &state.agents[&id];
    assert_eq!(worker.origin, AgentOrigin::Delegated);
    assert_eq!(worker.parent, Some(parent));
    assert_eq!(worker.thread, thread);
    assert_eq!(worker.machine, state.agents[&parent].machine);
    assert_eq!(worker.cwd, state.agents[&parent].cwd);
    assert_eq!(
        worker.task.as_deref(),
        Some("Check the parser. Report back.")
    );
    assert_eq!(
        worker.spec,
        AgentSpec {
            permission: Permission::Plan,
            ..chosen
        }
    );
    let items = world.transcript(thread).await;
    assert!(items.iter().any(|i| i.agent == id
        && matches!(
            &i.body, ItemBody::Prompt { from: None, text, .. } if text == task
        )));
    assert!(items.iter().any(|i| i.agent == parent && matches!(
        &i.body, ItemBody::Prompt { from: Some(from), text, .. } if *from == id && text.ends_with(&format!("\n{task}"))
    )));
    let error = world.call(handoff(id, codex(), "again")).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("depth"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_lead_and_the_user_share_running_and_total_limits() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "begin" || turn.prompt.contains("hold") {
            std::future::pending().await
        } else {
            Completed
        }
    }))
    .await;
    let limits = SpawnLimits {
        max_running: 1,
        max_total: 2,
        max_depth: 1,
    };
    let thread = world.thread(orchestrator(limits), "begin").await;
    let parent = world.state().threads[&thread].lead;
    world
        .until("working lead", |s| {
            (s.agents[&parent].status == AgentStatus::Working).then_some(())
        })
        .await;
    let request = handoff(parent, codex(), "hold");
    let id = start(&world, request.clone()).await;
    let error = world.call(request.clone()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    assert!(error.message.contains("running"));
    assert!(
        world
            .late_call(parent, Turn::spawn("second"))
            .await
            .is_err()
    );
    world.call(Request::Interrupt { agent: id }).await.unwrap();
    world
        .until("stopped helper", |s| {
            (s.agents[&id].status == AgentStatus::Stopped).then_some(())
        })
        .await;
    world
        .late_call(parent, Turn::spawn("second"))
        .await
        .unwrap();
    world
        .until("completed helper", |s| {
            s.children(parent)
                .find(|a| a.status == AgentStatus::Done)
                .map(|a| a.id)
        })
        .await;
    let error = world.call(request).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains('2'));
    let items = world.transcript(thread).await;
    assert!(items.iter().any(|i| i.agent == parent
        && i.turn.is_none()
        && i.body == ItemBody::AgentStarted { agent: id }));
    assert!(items.iter().any(|i| matches!(&i.body, ItemBody::Prompt { from: Some(from), text, .. } if *from == parent && text == "second")));
    world.call(Request::StopThread { thread }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_configured_workers_in_the_parents_thread_can_start() {
    let world = World::new(script(|_| async { Completed })).await;
    let solo = world
        .thread(Orchestration::Solo { agent: claude() }, "begin")
        .await;
    let member = |role: &str, agent| Member {
        role: role.into(),
        brief: String::new(),
        agent,
    };
    let team = Orchestration::Team {
        members: vec![member("Writer", claude()), member("Reader", codex())],
        limits: SpawnLimits::default(),
    };
    let thread = world.thread(team, "read").await;
    world.settled().await;
    let state = world.state();
    let parent = state.threads[&thread].lead;
    let solo_lead = state.threads[&solo].lead;
    let wrong = AgentSpec {
        permission: Permission::Ask,
        ..claude()
    };
    let error = world
        .call(handoff(solo_lead, claude(), "other thread"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("Orchestrator"));
    for request in [
        handoff(parent, codex(), "other member"),
        handoff(parent, wrong, "different permission"),
        handoff(parent, claude(), " \n\t"),
        handoff(parent, claude(), &"é".repeat((32 << 10) + 1)),
    ] {
        let failure = world.call(request).await.unwrap_err();
        assert_eq!(failure.code, ErrorCode::Invalid);
        assert!(!failure.message.is_empty());
    }
    let id = start(&world, handoff(parent, claude(), &"é".repeat(32 << 10))).await;
    world.settled().await;
    let state = world.state();
    assert_eq!(state.agents.len(), 4);
    assert_eq!(state.agents[&id].spec, claude());
    assert_eq!(state.agents[&id].thread, thread);
}

#[tokio::test(flavor = "multi_thread")]
async fn native_agents_untrusted_projects_and_archives_cannot_start_workers() {
    let world = World::new(script(|turn| async move {
        turn.emit(Event::Subagent {
            key: turn.key("native"),
            parent: None,
            name: None,
            task: None,
            model: None,
            status: AgentStatus::Done,
        })
        .await;
        Completed
    }))
    .await;
    let thread = world
        .thread(
            orchestrator(SpawnLimits {
                max_depth: 2,
                ..Default::default()
            }),
            "begin",
        )
        .await;
    world.settled().await;
    let state = world.state();
    let parent = state.threads[&thread].lead;
    let native = state.children(parent).next().unwrap().id;
    let refused = async |agent| {
        assert_eq!(
            world
                .call(handoff(agent, codex(), "read"))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        )
    };
    refused(native).await;
    let project = async |trusted, archived| {
        world
            .call(Request::UpdateProject {
                project: state.threads[&thread].project,
                name: None,
                trusted: Some(trusted),
                archived: Some(archived),
            })
            .await
            .unwrap();
    };
    project(false, false).await;
    refused(parent).await;
    project(true, true).await;
    refused(parent).await;
    project(true, false).await;
    world
        .call(Request::UpdateThread {
            thread,
            title: None,
            archived: Some(true),
            links: None,
        })
        .await
        .unwrap();
    refused(parent).await;
    world.check_replica().await;
    assert_eq!(world.state().agents.len(), 2);
}
