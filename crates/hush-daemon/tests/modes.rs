//! Whole threads in every orchestration mode, from the user's prompt to the end.

mod support;

use hush_core::{
    agent::*,
    harness::{Effort, HarnessKind, Permission},
    ids::AgentId,
    orchestration::*,
    request::{Answer, RequestBody},
    state::State,
    transcript::*,
};
use hush_daemon::hub::{Caller, Msg};
use hush_harness::{
    Event, ModelChoice,
    TurnOutcome::{self, *},
};
use hush_protocol::*;
use std::{sync::Arc, time::Duration};
use support::*;
use tokio::sync::{Notify, oneshot};

#[tokio::test(flavor = "multi_thread")]
async fn a_lead_delegates_and_gets_the_results_back() {
    let world = World::new(script(|turn| async move {
        match turn.prompt.as_str() {
            "ship it" => {
                turn.tool(Turn::spawn("part one")).await.unwrap();
                turn.tool(Turn::spawn("part two")).await.unwrap();
                turn.say("Waiting for them.").await;
            }
            p if p.contains("part one") => turn.say("one is {name} done").await,
            p if p.contains("part two") => {
                return Failed {
                    message: "no disk".into(),
                };
            }
            _ => turn.say("All in.").await,
        }
        Completed
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "ship it")
        .await;
    let lead = world.state().threads[&thread].lead;
    world
        .until("both results", |s| (s.agents.len() == 3).then_some(()))
        .await;
    world.settled().await;

    let told = world.prompts(lead).await[1..].join("\n");
    assert!(told.contains("finished.]\none is {name} done"), "{told}");
    assert!(told.contains("failed: no disk"), "{told}");
    let workers: Vec<_> = world
        .state()
        .children(lead)
        .map(|a| (a.origin, a.spec.clone()))
        .collect();
    assert_eq!(workers, vec![(AgentOrigin::Delegated, codex()); 2]);
    world.check_replica().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_an_agent_returns_its_result_only_once() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "go" {
            turn.tool(Turn::spawn("dig")).await.unwrap();
            let wait = AgentTool::WaitAgents {
                agents: vec![],
                timeout_secs: Some(20),
            };
            let result = turn.tool(wait).await.unwrap();
            turn.say(&result).await;
        } else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            turn.say("found gold").await;
        }
        Completed
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    assert_eq!(
        world.prompts(lead).await,
        ["go"],
        "the result must not be sent again"
    );
    let said = world.transcript(thread).await.into_iter().any(|i| {
        i.agent == lead && matches!(i.body, ItemBody::Text { text } if text.contains("found gold"))
    });
    assert!(said);
}

#[tokio::test(flavor = "multi_thread")]
async fn lanes_work_apart_in_their_own_worktrees() {
    let world = World::new(script(|turn| async move {
        std::fs::write(turn.launch.cwd.join("file.txt"), turn.agent().to_string()).unwrap();
        // Lanes must not know of each other.
        turn.tool(AgentTool::ListAgents).await.unwrap_err();
        Completed
    }))
    .await;
    let repo = repository(world.dir.path());
    let project = world.project_at(&repo).await;
    let mode = Orchestration::Lanes {
        lanes: vec![claude(), codex(), claude()],
    };
    let thread = world.thread_in(project, mode, "Fix: the *thing*!").await;
    world.settled().await;

    let state = world.state();
    let lanes: Vec<_> = state.thread_agents(thread).collect();
    for lane in &lanes {
        let text = std::fs::read_to_string(format!("{}/file.txt", lane.cwd)).unwrap();
        assert_eq!(text, lane.id.to_string());
        let checkout = lane.checkout.as_ref().unwrap();
        assert!(checkout.worktree);
        assert!(
            checkout
                .branch
                .as_ref()
                .unwrap()
                .starts_with("hush/fix-the-thing")
        );
    }
    assert_eq!(
        std::fs::read_to_string(repo.join("file.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        hush_daemon::git::checkout(&repo).unwrap().branch.unwrap(),
        "main"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipeline_hands_each_result_to_the_next_stage() {
    let world = World::new(script(|turn| async move {
        let stage = turn.prompt.lines().next().unwrap().to_string();
        assert!(turn.prompt.contains("tea"), "every stage knows the request");
        turn.say(&format!("{stage} result")).await;
        Completed
    }))
    .await;
    let stage = |name: &str| Stage {
        name: name.into(),
        instructions: name.into(),
        agent: claude(),
    };
    let mode = Orchestration::Pipeline {
        stages: vec![stage("Plan"), stage("Do"), stage("Check")],
    };
    let thread = world.thread(mode, "tea").await;
    world.settled().await;
    let state = world.state();
    assert_eq!(state.threads[&thread].run, None);
    let mut stages = state.thread_agents(thread);
    let prompts = world.prompts(stages.next().unwrap().id).await;
    assert_eq!(prompts, ["Plan\n\nThe user's request:\ntea"]);
    let second = world.prompts(stages.next().unwrap().id).await;
    assert!(
        second[0].ends_with("The previous stage's result:\nPlan result"),
        "{second:?}"
    );
    let third = world.prompts(stages.next().unwrap().id).await;
    assert!(
        third[0].ends_with("The previous stage's result:\nDo result"),
        "{third:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_loop_ends_when_the_reviewer_accepts_or_rounds_run_out() {
    for (accept_in, rounds) in [(2, 5), (9, 3)] {
        let world = World::new(script(move |turn| async move {
            if turn.prompt.starts_with("Review the work") {
                let accept = turn.prompt.contains(&format!("(round {accept_in})"));
                let notes = "more tests".into();
                turn.tool(AgentTool::Verdict { accept, notes })
                    .await
                    .unwrap();
            } else {
                turn.say("I wrote it.").await;
            }
            Completed
        }))
        .await;
        let mode = Orchestration::ReviewLoop {
            author: claude(),
            reviewer: codex(),
            max_rounds: rounds,
        };
        let thread = world.thread(mode, "write it").await;
        world
            .until("the loop to end", |s| {
                s.threads[&thread].run.is_none().then_some(())
            })
            .await;
        world.settled().await;
        let author = world.state().threads[&thread].lead;
        let prompts = world.prompts(author).await;
        assert_eq!(prompts.len(), accept_in.min(rounds as usize), "{prompts:?}");
        assert!(prompts[1..].iter().all(|p| p.contains("more tests")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_team_shares_a_board_and_messages() {
    let world = World::new(script(|turn| async move {
        let number = turn.number;
        if turn.prompt == "build" {
            let title = format!("task {number}");
            let task = AgentTool::AddTask {
                title,
                detail: None,
                blocked_by: vec![],
            };
            turn.tool(task).await.unwrap();
            if turn
                .launch
                .instructions
                .as_ref()
                .unwrap()
                .contains("Your part in the team: paint")
            {
                let text = "the paint is wet".into();
                turn.tool(AgentTool::MessageAgent {
                    agent: "nobody".into(),
                    text,
                })
                .await
                .unwrap_err();
                let list = turn.tool(AgentTool::ListAgents).await.unwrap();
                let mate = list.lines().find(|l| !l.contains("(you)")).unwrap();
                let agent = mate.split(',').next().unwrap().to_string();
                let text = "the paint is wet".into();
                turn.tool(AgentTool::MessageAgent { agent, text })
                    .await
                    .unwrap();
            }
        }
        Completed
    }))
    .await;
    let member = |role: &str, brief: &str| Member {
        role: role.into(),
        brief: brief.into(),
        agent: claude(),
    };
    let mode = Orchestration::Team {
        members: vec![member("Builder", "walls"), member("Painter", "paint")],
        limits: SpawnLimits::default(),
    };
    let thread = world.thread(mode, "build").await;
    world.settled().await;
    let state = world.state();
    assert_eq!(state.tasks.len(), 2);
    let builder = state
        .thread_agents(thread)
        .find(|a| a.role == "Builder")
        .unwrap()
        .id;
    let painter = state
        .thread_agents(thread)
        .find(|a| a.role == "Painter")
        .unwrap()
        .id;
    let heard = world.transcript(thread).await.into_iter().any(|i| {
        let wanted = ItemBody::Prompt {
            text: "the paint is wet".into(),
            from: Some(painter),
            images: vec![],
        };
        i.agent == builder && i.body == wanted
    });
    assert!(heard);
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_reach_the_user_and_answers_reach_the_harness() {
    let world = World::new(script(|turn| async move {
        let body = RequestBody::Approval {
            title: "rm -rf target".into(),
            detail: None,
            always: None,
        };
        match turn.ask(body).await {
            Some(Answer::Allow { .. }) => turn.say("deleted").await,
            _ => turn.say("kept").await,
        }
        Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "clean")
        .await;
    let request = world
        .until("the request", |s| s.requests.keys().next().copied())
        .await;
    let lead = world.state().threads[&thread].lead;
    world
        .until("the agent to wait", |s| {
            (s.agents[&lead].status == AgentStatus::Waiting).then_some(())
        })
        .await;

    let wrong = Answer::Allow { always: true };
    let refused = world
        .call(Request::Answer {
            request,
            answer: wrong,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Invalid);
    let answer = Answer::Allow { always: false };
    world
        .call(Request::Answer {
            request,
            answer: answer.clone(),
        })
        .await
        .unwrap();
    world.settled().await;
    let again = world
        .call(Request::Answer { request, answer })
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::NotFound);
    let items = world.transcript(thread).await;
    assert!(items.iter().any(|i| i.body
        == ItemBody::Text {
            text: "deleted".into()
        }));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_lead_stops_its_workers_and_nothing_restarts() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "go" {
            turn.tool(Turn::spawn("a")).await.unwrap();
            turn.tool(Turn::spawn("b")).await.unwrap();
        }
        std::future::pending::<TurnOutcome>().await
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    world
        .until("all to work", |s| {
            let working = s
                .agents
                .values()
                .filter(|a| a.status == AgentStatus::Working)
                .count();
            (working == 3).then_some(())
        })
        .await;
    world
        .call(Request::Interrupt { agent: lead })
        .await
        .unwrap();
    world.settled().await;
    let statuses: Vec<_> = world.state().agents.values().map(|a| a.status).collect();
    assert_eq!(statuses, [AgentStatus::Stopped; 3]);
    // The user speaking wakes it, together with what it had missed.
    world.send(lead, "and now?").await;
    world
        .until("it to work again", |s| {
            (s.agents[&lead].status == AgentStatus::Working).then_some(())
        })
        .await;
    let prompts = world.prompts(lead).await;
    assert_eq!(
        prompts
            .iter()
            .filter(|p| p.contains("was stopped before finishing"))
            .count(),
        2
    );
    assert_eq!(prompts.last().unwrap(), "and now?");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_resumes_the_same_conversation() {
    let hang = script(|turn| async move {
        turn.say("half").await;
        if turn.prompt == "go" {
            turn.tool(Turn::spawn("slow part")).await.unwrap();
            return Completed;
        }
        std::future::pending().await
    });
    let world = World::new(hang).await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    world
        .until("the worker to work", |s| {
            let worker = s.children(lead).next()?;
            let ready = worker.status == AgentStatus::Working && s.agents[&lead].session.is_some();
            (ready && !s.agents[&lead].status.is_active()).then_some(())
        })
        .await;
    let session = world.state().agents[&lead].session.clone();
    let dir = world.stop().await;

    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    let state = world.state();
    let worker = state.children(lead).next().unwrap();
    assert_eq!(worker.status, AgentStatus::Interrupted);
    assert_eq!(
        state.agents[&lead].status,
        AgentStatus::Done,
        "not started on its own"
    );
    world.send(lead, "continue").await;
    world.settled().await;
    let told = world.prompts(lead).await;
    assert!(
        told[1].contains("was cut off when hush restarted"),
        "{told:?}"
    );
    assert_eq!(told[2], "continue");
    assert_eq!(world.launches.lock().unwrap()[0].resume, session);
}

/// "Done 2h" must not become "Done now" because the program behind it has ended.
#[tokio::test(flavor = "multi_thread")]
async fn when_an_agent_finished_outlasts_its_program() {
    let mut program = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let pid = program.id();
    let world = World::new(script(move |turn| async move {
        turn.emit(Event::Process { pid }).await;
        Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let done = world.state().agents[&lead].clone();
    assert!(done.process.is_some());

    let dir = world.stop().await;
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    let now = world.state().agents[&lead].clone();
    assert_eq!((now.process, now.updated_at), (None, done.updated_at));
    let _ = program.kill();
    program.wait().unwrap();
}

/// Every client gets the whole state when it connects, in one message of limited size.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cannot_fill_the_state_until_no_client_can_connect() {
    let world = World::new(script(|turn| async move {
        if !turn.prompt.contains("go") {
            return Completed; // Another member's messages.
        }
        let link = |n: usize, title: usize| AgentTool::LinkThread {
            url: format!("https://example.com/{n}"),
            title: Some("x".repeat(title)),
        };
        let why = turn.tool(link(0, 12 << 20)).await.unwrap_err();
        assert!(why.contains("16 KiB"), "{why}");
        let list = turn.tool(AgentTool::ListAgents).await.unwrap();
        let mate = list.lines().find(|l| !l.contains("(you)")).unwrap();
        let mate = mate.split(',').next().unwrap();
        for n in 0..200 {
            let _ = turn.tool(link(n, 10_000)).await;
            let task = AgentTool::AddTask {
                title: "x".repeat(7_000),
                detail: Some("x".repeat(7_000)),
                blocked_by: vec![],
            };
            let _ = turn.tool(task).await;
            let message = AgentTool::MessageAgent {
                agent: mate.into(),
                text: "x".repeat(15_000),
            };
            let _ = turn.tool(message).await;
        }
        Completed
    }))
    .await;
    let member = |role: &str| Member {
        role: role.into(),
        brief: "write".into(),
        agent: claude(),
    };
    let team = Orchestration::Team {
        members: vec![member("A"), member("B")],
        limits: SpawnLimits::default(),
    };
    let thread = world.thread(team, "go").await;
    let full = |s: &State| {
        let tasks = s.tasks.values().filter(|t| t.thread == thread).count();
        (s.threads[&thread].links.len() == 50 && tasks == 100).then_some(())
    };
    world.until("a full thread", full).await;
    let bytes = serde_json::to_vec(&world.state()).unwrap().len();
    assert!(bytes < 4 << 20, "{bytes}");
}

#[tokio::test(flavor = "multi_thread")]
async fn links_can_be_added_by_agents_and_edited_by_the_user() {
    let world = World::new(script(|turn| async move {
        let link = |url: &str| AgentTool::LinkThread {
            url: url.into(),
            title: None,
        };
        turn.tool(link("https://github.com/a/b/pull/4/files"))
            .await
            .unwrap();
        turn.tool(link("https://github.com/a/b/pull/4/files"))
            .await
            .unwrap();
        turn.tool(link("file:///etc/passwd")).await.unwrap_err();
        Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "pr")
        .await;
    world.settled().await;
    let mut links = world.state().threads[&thread].links.clone();
    assert_eq!(
        links.iter().map(|l| l.label()).collect::<Vec<_>>(),
        ["a/b#4"]
    );
    links[0].title = Some("The big one".into());
    links.extend(hush_core::project::Link::new(
        "https://github.com/a/b/issues/9",
        None,
    ));
    let edit = |links| Request::UpdateThread {
        thread,
        title: None,
        archived: None,
        links,
    };
    world.call(edit(Some(links.clone()))).await.unwrap();
    world.call(edit(None)).await.unwrap();
    world
        .until("the links", |s| {
            (s.threads[&thread].links == links).then_some(())
        })
        .await;
    // Other devices will open it.
    let program = hush_core::project::Link {
        url: "file:///Applications/Calculator.app".into(),
        title: None,
    };
    let refused = world.call(edit(Some(vec![program]))).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Invalid);
    world.call(edit(Some(vec![]))).await.unwrap();
    world
        .until("no links", |s| {
            s.threads[&thread].links.is_empty().then_some(())
        })
        .await;
}

fn in_worktree(task: &str) -> AgentTool {
    AgentTool::SpawnAgent {
        task: task.into(),
        title: None,
        worker: None,
        worktree: true,
    }
}

fn delegates_in_worktree() -> Script {
    script(|turn| async move {
        if turn.prompt == "go" {
            let _ = turn.tool(in_worktree("dig")).await;
        }
        Completed
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_while_a_worktree_is_made_does_no_harm() {
    let world = World::new(delegates_in_worktree()).await;
    let repo = repository(world.dir.path());
    let slow = SlowCheckout::new(&repo);
    let project = world.project_at(&repo).await;
    let thread = world
        .thread_in(project, orchestrator(SpawnLimits::default()), "go")
        .await;
    slow.begun().await;
    world.call(Request::DeleteThread { thread }).await.unwrap();
    slow.finish().await;
    world.check_replica().await;
    assert!(world.state().agents.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_stopped_while_its_worktree_is_made_never_starts() {
    let world = World::new(delegates_in_worktree()).await;
    let repo = repository(world.dir.path());
    let slow = SlowCheckout::new(&repo);
    let project = world.project_at(&repo).await;
    let thread = world
        .thread_in(project, orchestrator(SpawnLimits::default()), "go")
        .await;
    slow.begun().await;
    world.call(Request::StopThread { thread }).await.unwrap();
    slow.finish().await;
    world.check_replica().await;
    let launches = world.launches.lock().unwrap().len();
    assert_eq!(launches, 1, "only the lead was ever started");
    assert!(
        world
            .state()
            .agents
            .values()
            .all(|a| a.status == AgentStatus::Stopped)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_works_in_the_project_folder_while_a_threads_worktree_is_made() {
    let world = World::new(script(|_| async { Completed })).await;
    let repo = repository(world.dir.path());
    let slow = SlowCheckout::new(&repo);
    let project = world.project_at(&repo).await;
    let create = Request::CreateThread {
        project,
        title: None,
        orchestration: Orchestration::Solo { agent: claude() },
        prompt: "first".into(),
        images: vec![],
        worktree: true,
    };
    let (created, ()) = tokio::join!(world.call(create), async {
        slow.begun().await;
        let lead = world
            .until("the lead", |s| s.agents.keys().next().copied())
            .await;
        world.send(lead, "second").await;
        slow.finish().await;
    });
    created.unwrap();
    world.settled().await;
    let lead = *world.state().agents.keys().next().unwrap();
    for launch in world.launches.lock().unwrap().iter() {
        assert!(
            launch
                .cwd
                .starts_with(world.dir.path().join("data/worktrees")),
            "{launch:?}"
        );
    }
    let mut prompts = world.prompts(lead).await;
    prompts.sort();
    assert_eq!(prompts, ["first", "second"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_workers_can_ask_for_worktrees_at_once() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "go" {
            let all = (0..12).map(|_| {
                let turn = turn.clone();
                tokio::spawn(async move { turn.tool(in_worktree("dig")).await })
            });
            for one in all.collect::<Vec<_>>() {
                one.await.unwrap().unwrap();
            }
        }
        Completed
    }))
    .await;
    let repo = repository(world.dir.path());
    let project = world.project_at(&repo).await;
    let limits = SpawnLimits {
        max_running: 12,
        ..SpawnLimits::default()
    };
    world.thread_in(project, orchestrator(limits), "go").await;
    world
        .until("the workers", |s| (s.agents.len() == 13).then_some(()))
        .await;
    world.settled().await;
    let problems: Vec<_> = world
        .state()
        .agents
        .values()
        .filter_map(|a| a.problem.clone())
        .collect();
    assert_eq!(problems, Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strange_git_folder_does_not_hold_up_the_daemon() {
    let world = World::new(script(|_| async { Completed })).await;
    let folder = world.dir.path().join("strange");
    std::fs::create_dir(&folder).unwrap();
    // Reading a pipe that nobody writes to never ends.
    let made = std::process::Command::new("mkfifo")
        .arg(folder.join(".git"))
        .status();
    assert!(made.unwrap().success());
    let project = world.project_at(&folder).await;
    let solo = Orchestration::Solo { agent: claude() };
    world.thread_in(project, solo, "hello").await;
    world.settled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn talking_to_a_later_stage_does_not_disturb_the_pipeline() {
    let (chatting, planned) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let world = World::new(script({
        let (chatting, planned) = (chatting.clone(), planned.clone());
        move |turn| {
            let (chatting, planned) = (chatting.clone(), planned.clone());
            async move {
                match turn.prompt.lines().next().unwrap() {
                    "Plan" => planned.notified().await,
                    "how are you" => {
                        chatting.notified().await;
                        turn.say("just a chat").await;
                        return Completed;
                    }
                    _ => {}
                }
                turn.say(&format!("{} result", turn.prompt.lines().next().unwrap()))
                    .await;
                Completed
            }
        }
    }))
    .await;
    let stage = |name: &str| Stage {
        name: name.into(),
        instructions: name.into(),
        agent: claude(),
    };
    let stages = vec![stage("Plan"), stage("Do"), stage("Check")];
    let thread = world
        .thread(Orchestration::Pipeline { stages }, "tea")
        .await;
    let ids: Vec<_> = world.state().thread_agents(thread).map(|a| a.id).collect();
    world.send(ids[1], "how are you").await;
    planned.notify_one();
    world
        .until("the next step to wait for the chat to end", |s| {
            (!s.agents[&ids[1]].queued.is_empty()).then_some(())
        })
        .await;
    chatting.notify_one();
    world.settled().await;
    let last = world.prompts(ids[2]).await;
    assert_eq!(last.len(), 1);
    assert!(
        last[0].ends_with("The previous stage's result:\nDo result"),
        "{last:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipeline_restarted_right_after_a_stop_runs_to_its_end() {
    let world = World::new(script(|turn| async move {
        if turn.prompt.contains("wrong") {
            std::future::pending::<()>().await;
        }
        Completed
    }))
    .await;
    let stage = |name: &str| Stage {
        name: name.into(),
        instructions: name.into(),
        agent: claude(),
    };
    let stages = vec![stage("Plan"), stage("Do")];
    let thread = world
        .thread(Orchestration::Pipeline { stages }, "wrong")
        .await;
    let ids: Vec<_> = world.state().thread_agents(thread).map(|a| a.id).collect();
    world
        .until("it to work", |s| {
            (s.agents[&ids[0]].status == AgentStatus::Working).then_some(())
        })
        .await;
    // Both before the harness can react to the first.
    let send = Request::Send {
        agent: ids[0],
        text: "right".into(),
        images: vec![],
    };
    for request in [Request::StopThread { thread }, send] {
        let (reply, _) = oneshot::channel();
        let caller = Caller::User;
        let call = Msg::Call {
            conn: CONN,
            caller,
            request,
            reply,
        };
        world
            .inbox
            .send(call)
            .unwrap_or_else(|_| panic!("the hub is gone"));
    }
    let done = |s: &State| (s.agents[&ids[1]].status == AgentStatus::Done).then_some(());
    world.until("the second stage", done).await;
    world.settled().await;
    assert!(world.prompts(ids[1]).await[0].contains("right"));
}

/// The usual moment to stop: the lead has delegated and waits for the results.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_wakes_nobody_and_reaches_every_level() {
    for whole_thread in [true, false] {
        let world = World::new(script(|turn| async move {
            match &*turn.prompt {
                "go" => drop(turn.tool(Turn::spawn("middle")).await.unwrap()),
                p if p.contains("middle") => drop(turn.tool(Turn::spawn("bottom")).await.unwrap()),
                p if p.contains("bottom") => std::future::pending().await,
                _ => {}
            }
            Completed
        }))
        .await;
        let limits = SpawnLimits {
            max_depth: 2,
            ..SpawnLimits::default()
        };
        let thread = world.thread(orchestrator(limits), "go").await;
        let lead = world.state().threads[&thread].lead;
        let resting = |s: &State| {
            let statuses: Vec<_> = s.agents.values().map(|a| a.status).collect();
            (statuses == [AgentStatus::Done, AgentStatus::Done, AgentStatus::Working]).then_some(())
        };
        // The middle one's result wakes the lead once more.
        while world.prompts(lead).await.len() < 2 {
            world.until("only the last one to work", resting).await;
        }
        world.until("only the last one to work", resting).await;
        let stop = match whole_thread {
            true => Request::StopThread { thread },
            false => Request::Interrupt { agent: lead },
        };
        world.call(stop).await.unwrap();
        world.settled().await;
        let statuses: Vec<_> = world.state().agents.values().map(|a| a.status).collect();
        assert_eq!(statuses, [AgentStatus::Stopped; 3]);
        assert_eq!(world.launches.lock().unwrap().len(), 3);
        assert_eq!(
            world.prompts(lead).await.len(),
            2,
            "the stop started a new turn"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_agent_cannot_act_through_a_call_still_on_its_way() {
    let world = World::new(script(|_| async {
        std::future::pending::<TurnOutcome>().await
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    let working = |s: &State| (s.agents[&lead].status == AgentStatus::Working).then_some(());
    world.until("it to work", working).await;
    world.call(Request::StopThread { thread }).await.unwrap();
    let refused = world.late_call(lead, Turn::spawn("more")).await;
    assert!(refused.unwrap_err().contains("stopped"));
    world.settled().await;
    let refused = world.late_call(lead, Turn::spawn("more")).await;
    assert!(refused.unwrap_err().contains("stopped"));
    world.settled().await;
    assert_eq!(world.state().agents.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cores_cannot_be_claimed_after_the_turn_they_were_for() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let claim = AgentTool::ClaimCores {
        machine: None,
        count: Some(2),
        cores: None,
        prefer: None,
        reason: None,
    };
    world.late_call(lead, claim).await.unwrap_err();
    world.check_replica().await;
    assert!(
        world.state().leases.is_empty(),
        "nothing would ever release them"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_subagents_question_outlives_the_turn_but_not_the_session() {
    // A new permission needs a new session, and stopping the parent ends its session.
    let lower = |agent| Request::SetAgent {
        agent,
        model: Setting::Keep,
        effort: Setting::Keep,
        permission: Some(Permission::Plan),
    };
    background_subagent(lower).await;
    background_subagent(|agent| Request::Interrupt { agent }).await;
}

async fn background_subagent(end_session: impl Fn(AgentId) -> Request) {
    let world = World::new(script(|turn| async move {
        let key = turn.key("sub");
        turn.emit(Event::Subagent {
            key: key.clone(),
            parent: None,
            name: None,
            task: None,
            model: None,
            status: AgentStatus::Working,
        })
        .await;
        turn.call(Some(key.clone()), "build", ToolStatus::Running)
            .await;
        turn.emit(Event::Request {
            key: turn.key("ask"),
            agent: Some(key),
            call: None,
            body: RequestBody::Approval {
                title: "rm -rf target".into(),
                detail: None,
                always: None,
            },
        })
        .await;
        Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    let done = |s: &State| (s.agents[&lead].status == AgentStatus::Done).then_some(());
    world.until("the turn to end", done).await;
    let state = world.state();
    let sub = state.children(lead).next().unwrap();
    assert_eq!(
        state.requests.values().map(|r| r.agent).collect::<Vec<_>>(),
        [sub.id]
    );
    assert_eq!(sub.status, AgentStatus::Waiting);
    let calls = async || {
        let status = |i: Item| match i.body {
            ItemBody::Tool(call) => Some(call.status),
            _ => None,
        };
        world
            .transcript(thread)
            .await
            .into_iter()
            .filter_map(status)
            .collect::<Vec<_>>()
    };
    assert_eq!(calls().await, [ToolStatus::Running], "it is still at work");
    let stop = world.call(Request::Interrupt { agent: sub.id }).await;
    assert_eq!(
        stop.unwrap_err().code,
        ErrorCode::Conflict,
        "only its harness can stop it"
    );

    world.call(end_session(lead)).await.unwrap();
    world.check_replica().await;
    let state = world.state();
    assert!(
        state.requests.is_empty(),
        "nobody can receive the answer any more"
    );
    assert_eq!(calls().await, [ToolStatus::Cancelled]);
    assert_eq!(state.agents[&sub.id].status, AgentStatus::Interrupted);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_in_a_project_that_is_no_longer_trusted() {
    let world = World::new(script(|_| async { Completed })).await;
    let project = world.project().await;
    let thread = world
        .thread_in(project, Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
    let trust = |trusted| Request::UpdateProject {
        project,
        name: None,
        trusted: Some(trusted),
        archived: None,
    };
    world.call(trust(false)).await.unwrap();
    let agent = world.state().threads[&thread].lead;
    let send = Request::Send {
        agent,
        text: "again".into(),
        images: vec![],
    };
    let refused = world.call(send.clone()).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    world.call(trust(true)).await.unwrap();
    world.call(send).await.unwrap();
    world.settled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_agent_cannot_use_a_freer_one_it_started_before() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "go" {
            turn.tool(Turn::spawn("dig")).await.unwrap();
        } else if turn.prompt == "now" {
            let list = turn.tool(AgentTool::ListAgents).await.unwrap();
            let worker = list.lines().find(|l| !l.contains("(you)")).unwrap();
            let agent = worker.split(',').next().unwrap().to_string();
            let text = "delete it all".into();
            let sent = turn.tool(AgentTool::MessageAgent { agent, text }).await;
            turn.say(&format!("{sent:?}")).await;
        }
        Completed
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    world
        .until("the worker", |s| (s.agents.len() == 2).then_some(()))
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let worker = world.state().children(lead).next().unwrap().id;
    let lower = Request::SetAgent {
        agent: lead,
        model: Setting::Keep,
        effort: Setting::Keep,
        permission: Some(Permission::Plan),
    };
    world.call(lower).await.unwrap();
    world.send(lead, "now").await;
    world.settled().await;
    assert_eq!(world.prompts(worker).await.len(), 1);
}

/// Two agents that never stop talking are paused. The user's word wakes both.
#[tokio::test(flavor = "multi_thread")]
async fn a_word_from_the_user_lets_every_paused_agent_go_on() {
    let world = World::new(script(|turn| async move {
        // Long enough to reach the limit, and then to come to an end.
        if turn.prompt != "hush" && turn.number < 104 {
            let list = turn.tool(AgentTool::ListAgents).await.unwrap();
            let mate = list.lines().find(|l| !l.contains("(you)")).unwrap();
            let agent = mate.split(',').next().unwrap().to_string();
            let text = "your turn".into();
            turn.tool(AgentTool::MessageAgent { agent, text })
                .await
                .unwrap();
        }
        Completed
    }))
    .await;
    let member = |role: &str| Member {
        role: role.into(),
        brief: "talk".into(),
        agent: claude(),
    };
    let mode = Orchestration::Team {
        members: vec![member("A"), member("B")],
        limits: SpawnLimits::default(),
    };
    world.thread(mode, "talk").await;
    let paused = |s: &State| {
        let idle = s.agents.values().all(|a| !a.status.is_active());
        idle.then(|| {
            s.agents
                .values()
                .find(|a| !a.queued.is_empty())
                .map(|a| a.id)
        })?
    };
    let paused = world.until("the pause", paused).await;
    let other = *world.state().agents.keys().find(|a| **a != paused).unwrap();
    world.send(other, "hush").await;
    world.settled().await;
}

/// Harnesses give up on a tool call when they are stopped, but do not say so.
#[tokio::test(flavor = "multi_thread")]
async fn results_awaited_when_the_agent_was_stopped_reach_it_later() {
    let world = World::new(script(|turn| async move {
        if turn.prompt == "go" {
            turn.tool(Turn::spawn("dig")).await.unwrap();
            let wait = AgentTool::WaitAgents {
                agents: vec![],
                timeout_secs: None,
            };
            tokio::spawn({
                let turn = turn.clone();
                async move { turn.tool(wait).await }
            });
        }
        if !turn.prompt.contains("and now?") {
            std::future::pending::<()>().await;
        }
        Completed
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    world
        .until("both to work", |s| {
            let working = s
                .agents
                .values()
                .filter(|a| a.status == AgentStatus::Working);
            (working.count() == 2).then_some(())
        })
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    world
        .call(Request::Interrupt { agent: lead })
        .await
        .unwrap();
    world.settled().await;
    world.send(lead, "and now?").await;
    world.settled().await;
    let prompts = world.prompts(lead).await;
    assert!(
        prompts
            .iter()
            .any(|p| p.contains("was stopped before finishing")),
        "{prompts:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_folder_is_gone_says_so() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    // Its session ends, so that the next message needs a new one.
    let lower = Request::SetAgent {
        agent: lead,
        model: Setting::Keep,
        effort: Setting::Keep,
        permission: Some(Permission::Plan),
    };
    world.call(lower).await.unwrap();
    std::fs::remove_dir_all(&world.state().agents[&lead].cwd).unwrap();
    world.send(lead, "again").await;
    world.settled().await;
    let problem = world.state().agents[&lead].problem.clone();
    assert!(
        problem.as_ref().is_some_and(|p| p.contains("is gone")),
        "{problem:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_stopped_while_its_worktree_is_made_keeps_the_request() {
    let world = World::new(script(|_| async { Completed })).await;
    let repo = repository(world.dir.path());
    let slow = SlowCheckout::new(&repo);
    let project = world.project_at(&repo).await;
    let create = Request::CreateThread {
        project,
        title: None,
        orchestration: Orchestration::Solo { agent: claude() },
        prompt: "first".into(),
        images: vec![],
        worktree: true,
    };
    let (created, ()) = tokio::join!(world.call(create), async {
        slow.begun().await;
        let thread = world
            .until("it", |s| s.threads.keys().next().copied())
            .await;
        world.call(Request::StopThread { thread }).await.unwrap();
        slow.finish().await;
    });
    created.unwrap();
    assert!(world.launches.lock().unwrap().is_empty());
    let lead = *world.state().agents.keys().next().unwrap();
    world.send(lead, "go on").await;
    world.settled().await;
    assert_eq!(world.prompts(lead).await, ["first", "go on"]);
}

/// A bug in one adapter must not leave an agent at work, or a client waiting, forever.
#[tokio::test(flavor = "multi_thread")]
async fn a_bug_in_an_adapter_is_told_and_holds_nothing_up() {
    let abilities = hush_core::harness::Capabilities {
        reports_limits: true,
        ..full()
    };
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let world = World::with(dir, abilities, script(|_| async { Completed })).await;
    let agent = AgentSpec {
        model: Some(BUGGY.into()),
        ..claude()
    };
    let thread = world.thread(Orchestration::Solo { agent }, "go").await;
    world.settled().await;
    let state = world.state();
    let lead = &state.agents[&state.threads[&thread].lead];
    assert_eq!(lead.status, AgentStatus::Failed);
    assert!(
        lead.problem.as_ref().unwrap().contains("a bug in hush"),
        "{lead:?}"
    );

    // The second time shows that the first is not thought to be running still.
    for _ in 0..2 {
        world.call(Request::RefreshLimits).await.unwrap();
    }
    world.check_replica().await;
    let limits = world.state().limits;
    let told = |l: &hush_core::limits::AccountLimits| l.error.as_ref().unwrap().contains("a bug");
    assert!(limits.len() == 2 && limits.iter().all(told), "{limits:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn lanes_that_cannot_all_be_made_leave_nothing_behind_but_work() {
    let world = World::new(script(|_| async { Completed })).await;
    let repo = repository(world.dir.path());
    // The second worktree gets a file of its own, and the third cannot be finished.
    let slow = SlowCheckout::new(&repo);
    let hook = "#!/bin/sh\nhere=$(dirname \"$0\")\necho >> \"$here/count\"\n\
                case $(wc -l < \"$here/count\") in *2) echo mine > new.txt;; *3) exit 1;; esac\n";
    std::fs::write(slow.hook(), hook).unwrap();
    let project = world.project_at(&repo).await;
    let mode = Orchestration::Lanes {
        lanes: vec![claude(), claude(), claude()],
    };
    let create = Request::CreateThread {
        project,
        title: None,
        orchestration: mode,
        prompt: "race".into(),
        images: vec![],
        worktree: false,
    };
    world.call(create).await.unwrap_err();
    world.check_replica().await;
    assert!(world.state().threads.is_empty());
    let left: Vec<_> = std::fs::read_dir(world.dir.path().join("data/worktrees"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(
        std::fs::read_to_string(left[0].join("new.txt")).unwrap(),
        "mine\n"
    );
    let branches = std::process::Command::new("git")
        .arg("branch")
        .current_dir(&repo)
        .output();
    let branches = String::from_utf8(branches.unwrap().stdout).unwrap();
    assert_eq!(branches.lines().count(), 2, "{branches}");
}

/// Harnesses save their session as they end.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_threads_scratch_files_go_after_its_harness() {
    struct Farewell(std::path::PathBuf, Arc<Notify>);
    impl Drop for Farewell {
        fn drop(&mut self) {
            std::fs::create_dir_all(&self.0).unwrap();
            std::fs::write(self.0.join("session.json"), "{}").unwrap();
            self.1.notify_one();
        }
    }
    let ended = Arc::new(Notify::new());
    let world = World::new(script({
        let ended = ended.clone();
        move |turn| {
            let farewell = Farewell(turn.launch.scratch.clone(), ended.clone());
            async move {
                let _farewell = farewell;
                std::future::pending::<TurnOutcome>().await
            }
        }
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let working = |s: &State| {
        s.agents
            .values()
            .find(|a| a.status == AgentStatus::Working)
            .map(|_| ())
    };
    world.until("it to work", working).await;
    let scratch = world.launches.lock().unwrap()[0].scratch.clone();
    world.call(Request::DeleteThread { thread }).await.unwrap();
    ended.notified().await;
    for _ in 0..100 {
        if !scratch.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} is still there", scratch.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_with_and_without_images_keep_their_order() {
    let world = World::new(script(|_| async { Completed })).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "0")
        .await;
    world.settled().await;
    let agent = world.state().threads[&thread].lead;
    let send = |text: &str, image: Option<&str>| {
        let images = image.map(|base64| ImageUpload {
            mime: "image/png".into(),
            base64: base64.into(),
        });
        let (text, images) = (text.into(), images.into_iter().collect());
        world.ask(Request::Send {
            agent,
            text,
            images,
        })
    };
    // Large enough that writing it takes longer than reading the next request.
    let large = "AAAA".repeat(2 << 20);
    let answers = [
        send("1", Some(&large)),
        send("2", None),
        send("damaged", Some("?")),
        send("3", Some(&large)),
        send("4", None),
    ];
    let mut refused = vec![];
    for answer in answers {
        refused.push(answer.await.unwrap().is_err());
    }
    assert_eq!(refused, [false, false, true, false, false]);
    // An answer comes after what it caused, so all of them are there.
    world.check_replica().await;
    world.settled().await;
    let items = world.transcript(thread).await;
    let prompts = items.into_iter().filter_map(|i| match i.body {
        ItemBody::Prompt { text, images, .. } => Some((text, images)),
        _ => None,
    });
    let prompts: Vec<_> = prompts.collect();
    let texts: Vec<_> = prompts.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(texts, ["0", "1", "2", "3", "4"]);
    for (text, images) in prompts {
        assert_eq!(images.len(), usize::from(text == "1" || text == "3"));
        for image in images {
            assert_eq!(std::fs::metadata(image).unwrap().len(), 6 << 20);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_of_another_mode_is_refused_with_the_mode_that_has_it() {
    let world = World::new(script(|turn| async move {
        let verdict = AgentTool::Verdict {
            accept: true,
            notes: String::new(),
        };
        let add = AgentTool::AddTask {
            title: "x".into(),
            detail: None,
            blocked_by: vec![],
        };
        for (tool, mode) in [
            (Turn::spawn("dig"), "Orchestrator"),
            (AgentTool::ListAgents, "Orchestrator"),
            (AgentTool::ListTasks, "Agent team"),
            (add, "Agent team"),
            (verdict, "Review loop"),
        ] {
            let why = turn.tool(tool).await.unwrap_err();
            turn.say(&format!("{}: {why}", why.contains(mode))).await;
        }
        turn.tool(AgentTool::FleetStatus).await.unwrap();
        turn.say("done").await;
        Completed
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
    let texts = world
        .transcript(thread)
        .await
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::Text { text } => Some(text),
            _ => None,
        });
    let texts: Vec<_> = texts.collect();
    assert_eq!(texts.len(), 6, "{texts:?}");
    assert!(
        texts[..5].iter().all(|t| t.starts_with("true: ")),
        "{texts:?}"
    );
    assert!(world.state().tasks.is_empty());
}

/// Talking into running turns starts none, so a count of turns alone would never end it.
#[tokio::test(flavor = "multi_thread")]
async fn agents_cannot_talk_into_each_others_turns_forever() {
    let enough = Arc::new(Notify::new());
    let steer = hush_core::harness::Capabilities {
        steer: true,
        ..full()
    };
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let world = World::with(
        dir,
        steer,
        script({
            let enough = enough.clone();
            move |turn| {
                let enough = enough.clone();
                async move {
                    let brief = turn.launch.instructions.as_ref().unwrap();
                    if brief.contains("Your part in the team: listen") {
                        enough.notified().await;
                        return Completed;
                    }
                    let list = turn.tool(AgentTool::ListAgents).await.unwrap();
                    let mate = list.lines().find(|l| !l.contains("(you)")).unwrap();
                    let agent = mate.split(',').next().unwrap().to_string();
                    for i in 0..150 {
                        let (agent, text) = (agent.clone(), format!("word {i};"));
                        turn.tool(AgentTool::MessageAgent { agent, text })
                            .await
                            .unwrap();
                    }
                    Completed
                }
            }
        }),
    )
    .await;
    let member = |brief: &str| Member {
        role: brief.into(),
        brief: brief.into(),
        agent: claude(),
    };
    let mode = Orchestration::Team {
        members: vec![member("listen"), member("talk")],
        limits: SpawnLimits::default(),
    };
    let thread = world.thread(mode, "go").await;
    let ids: Vec<_> = world.state().thread_agents(thread).map(|a| a.id).collect();
    let said_all = |s: &State| (s.agents[&ids[1]].status == AgentStatus::Done).then_some(());
    world.until("the talker to finish", said_all).await;
    let heard = world.prompts(ids[0]).await.len();
    assert!(heard <= 100, "{heard} messages without the user");
    world.send(ids[0], "go on").await;
    world.check_replica().await;
    let heard = world.prompts(ids[0]).await;
    for i in 0..150 {
        let word = format!("word {i};");
        assert_eq!(
            heard.iter().filter(|p| p.contains(&word)).count(),
            1,
            "{word}"
        );
    }
    enough.notify_one();
    world.settled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_worker_starts_again_only_when_there_is_room() {
    for stopped in [false, true] {
        let room = Arc::new(Notify::new());
        let world = World::new(script({
            let room = room.clone();
            move |turn| {
                let room = room.clone();
                async move {
                    match &*turn.prompt {
                        "go" => drop(turn.tool(Turn::spawn("first")).await.unwrap()),
                        "now" => {
                            turn.tool(Turn::spawn("second")).await.unwrap();
                            let list = turn.tool(AgentTool::ListAgents).await.unwrap();
                            let first = list.lines().find(|l| l.ends_with(": first")).unwrap();
                            let agent = first.split(',').next().unwrap().to_string();
                            let text = "more".into();
                            let more = AgentTool::MessageAgent { agent, text };
                            turn.say(&turn.tool(more).await.unwrap()).await;
                            let wait = AgentTool::WaitAgents {
                                agents: vec![],
                                timeout_secs: Some(0),
                            };
                            turn.say(&turn.tool(wait).await.unwrap()).await;
                        }
                        p if p.contains("second") => room.notified().await,
                        _ => {}
                    }
                    Completed
                }
            }
        }))
        .await;
        let limits = SpawnLimits {
            max_running: 1,
            ..SpawnLimits::default()
        };
        let thread = world.thread(orchestrator(limits), "go").await;
        let lead = world.state().threads[&thread].lead;
        let first = world
            .until("the first", |s| s.children(lead).next().map(|a| a.id))
            .await;
        world.settled().await;
        world.send(lead, "now").await;
        world
            .until("the first to wait for room", |s| {
                let resting = s.agents[&lead].status == AgentStatus::Done;
                (resting && !s.agents[&first].queued.is_empty()).then_some(())
            })
            .await;
        assert_eq!(world.state().agents[&first].status, AgentStatus::Done);
        if stopped {
            world
                .call(Request::Interrupt { agent: first })
                .await
                .unwrap();
        }
        room.notify_one();
        world.settled().await;
        let prompts = world.prompts(first).await.len();
        assert_eq!(prompts, if stopped { 1 } else { 2 });
        assert_eq!(world.seen.lock().unwrap().most_running[&thread], 1);
        let texts = world
            .transcript(thread)
            .await
            .into_iter()
            .filter_map(|i| match i.body {
                ItemBody::Text { text } => Some(text),
                _ => None,
            });
        let texts: Vec<_> = texts.collect();
        assert!(
            texts[0].contains("starts on it when one has finished"),
            "{texts:?}"
        );
        let name = &world.state().agents[&first].persona.name;
        assert!(
            texts[1].contains("Still running") && texts[1].contains(name),
            "{texts:?}"
        );
    }
}

/// A harness that is busy with "go" until it is told to go on.
fn busy(go_on: &Arc<Notify>) -> Script {
    let go_on = go_on.clone();
    script(move |turn| {
        let go_on = go_on.clone();
        async move {
            if turn.prompt == "go" {
                go_on.notified().await;
            }
            Completed
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_can_be_taken_back_until_it_is_delivered() {
    let go_on = Arc::new(Notify::new());
    let world = World::new(busy(&go_on)).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    for text in ["one", "two", "three"] {
        world.send(lead, text).await;
    }
    world.check_replica().await;
    let queued = world.state().agents[&lead].queued.clone();
    let [one, two, three] = [0, 1, 2].map(|i| queued[i].id);
    let remove = |message| Request::RemoveQueued {
        agent: lead,
        message,
    };
    world.call(remove(two)).await.unwrap();
    world.check_replica().await;
    let left: Vec<_> = world.state().agents[&lead]
        .queued
        .iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(left, [one, three]);

    go_on.notify_one();
    world.settled().await;
    assert_eq!(world.prompts(lead).await, ["go", "one", "three"]);
    for gone in [one, two] {
        let late = world.call(remove(gone)).await.unwrap_err();
        assert_eq!(late.code, ErrorCode::Conflict);
        assert!(late.message.contains("too late"), "{late}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_keeps_its_id_when_the_daemon_restarts() {
    let world = World::new(busy(&Arc::default())).await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    world.send(lead, "one").await;
    world.check_replica().await;
    let queued = world.state().agents[&lead].queued.clone();
    assert_eq!(queued.len(), 1);
    let world = World::with(world.stop().await, full(), busy(&Arc::default())).await;
    assert_eq!(world.state().agents[&lead].queued, queued);
    let message = queued[0].id;
    world
        .call(Request::RemoveQueued {
            agent: lead,
            message,
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_users_own_messages_can_be_taken_back() {
    let go_on = Arc::new(Notify::new());
    let world = World::new(script({
        let go_on = go_on.clone();
        move |turn| {
            let go_on = go_on.clone();
            async move {
                if turn.prompt == "go" {
                    turn.tool(Turn::spawn("dig")).await.unwrap();
                    go_on.notified().await;
                }
                Completed
            }
        }
    }))
    .await;
    let thread = world
        .thread(orchestrator(SpawnLimits::default()), "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    let result = |s: &State| s.agents[&lead].queued.first().map(|m| m.id);
    let message = world.until("the worker's result", result).await;
    let refused = world
        .call(Request::RemoveQueued {
            agent: lead,
            message,
        })
        .await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Forbidden);
    go_on.notify_one();
    world.settled().await;
    assert_eq!(world.prompts(lead).await.len(), 2, "the result was lost");
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_back_the_request_ends_only_the_run_it_would_have_started() {
    let stage = |name: &str| Stage {
        name: name.into(),
        instructions: name.into(),
        agent: claude(),
    };
    let pipeline = Orchestration::Pipeline {
        stages: vec![stage("Plan"), stage("Do")],
    };
    let review = Orchestration::ReviewLoop {
        author: claude(),
        reviewer: codex(),
        max_rounds: 1,
    };
    for mode in [pipeline, review] {
        let fail = Arc::new(Notify::new());
        let world = World::new(script({
            let fail = fail.clone();
            move |turn| {
                let fail = fail.clone();
                async move {
                    if turn.number == 1 {
                        fail.notified().await;
                        return Failed {
                            message: "no disk".into(),
                        };
                    }
                    turn.say(&turn.prompt).await;
                    Completed
                }
            }
        }))
        .await;
        let thread = world.thread(mode, "tea").await;
        let (lead, second) = world
            .until("the second agent at work", |s| {
                let lead = s.threads.get(&thread)?.lead;
                s.thread_agents(thread)
                    .find(|a| a.id != lead && a.status == AgentStatus::Working)
                    .map(|a| (lead, a.id))
            })
            .await;

        // Reopen the lead for a chat and hold it there so Stop cannot finish the turn.
        let held = world.starts.lock().await;
        world
            .call(Request::SetAgent {
                agent: lead,
                model: Setting::Keep,
                effort: Setting::Keep,
                permission: Some(Permission::Ask),
            })
            .await
            .unwrap();
        world.send(lead, "chat").await;
        fail.notify_one();
        world
            .until("the run to fail", |s| {
                s.threads[&thread].run.is_none().then_some(())
            })
            .await;

        let request = "Make coffee\nwith milk";
        world.send(lead, request).await;
        world.check_replica().await;
        let first = world.state().agents[&lead].queued[0].clone();
        assert_eq!(first.user_text(), Some(request));
        world.call(Request::StopThread { thread }).await.unwrap();
        world.check_replica().await;
        let state = world.state();
        assert!(state.threads[&thread].run.is_none());
        let stopped = &state.agents[&lead].queued[0];
        assert_eq!(stopped.id, first.id);
        let draft = stopped.user_text().unwrap();
        assert_eq!(draft, request);

        let remove = |message| Request::RemoveQueued {
            agent: lead,
            message,
        };
        world.send(lead, request).await;
        world.call(remove(stopped.id)).await.unwrap();
        world.check_replica().await;
        assert!(world.state().threads[&thread].run.is_some());
        let current = world.state().agents[&lead].queued[0].id;
        world.call(remove(current)).await.unwrap();
        world.check_replica().await;
        assert!(world.state().threads[&thread].run.is_none());

        let edited = format!("{draft} and sugar");
        world.send(lead, &edited).await;
        drop(held);
        world.settled().await;
        let told = world.prompts(lead).await;
        assert_eq!(told.len(), 3);
        assert_eq!(told[2], told[0].replace("tea", &edited));
        assert!(said(&world, thread).await.contains(&told[2]));
        let next = world.prompts(second).await;
        assert_eq!(next.len(), 2);
        assert!(next[1].contains(&edited));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_and_effort_can_go_back_to_the_harnesss_default() {
    let world = World::new(script(|_| async { Completed })).await;
    let chosen = AgentSpec {
        model: Some("big".into()),
        effort: Some(Effort::High),
        ..claude()
    };
    let thread = world
        .thread(Orchestration::Solo { agent: chosen }, "go")
        .await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let set = async |change: serde_json::Value| {
        let mut request = serde_json::json!({ "do": "set_agent", "agent": lead });
        request
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        world
            .call(serde_json::from_value(request).unwrap())
            .await
            .unwrap();
        world.check_replica().await;
        let spec = world.state().agents[&lead].spec.clone();
        (spec.model, spec.effort)
    };
    let big = || Some("big".to_string());
    let kept = set(serde_json::json!({})).await;
    assert_eq!(kept, (big(), Some(Effort::High)));
    let lower = set(serde_json::json!({ "effort": { "set": "low" } })).await;
    assert_eq!(lower, (big(), Some(Effort::Low)));
    let default = set(serde_json::json!({ "effort": "default", "model": "keep" })).await;
    assert_eq!(default, (big(), None));
    // With another permission it also needs a new session, which must not get the old model.
    let both = set(serde_json::json!({ "model": "default", "permission": "plan" })).await;
    assert_eq!(both, (None, None));
    world.send(lead, "again").await;
    world.settled().await;
    let launches = world.launches.lock().unwrap();
    assert_eq!((launches.len(), &launches[1].spec.model), (2, &None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_needs_every_harness_it_names() {
    let world = World::new(script(|_| async { Completed })).await;
    let project = world.project().await;
    let state = world.state();
    let [missing, signed_out, broken] = [0, 1, 2].map(|case| {
        let mut found = state.machines[&here()].harnesses.clone();
        let codex = found
            .iter_mut()
            .find(|h| h.kind == HarnessKind::Codex)
            .unwrap();
        match case {
            0 => codex.path = None,
            1 => codex.auth = hush_core::harness::AuthState::SignedOut,
            _ => codex.problem = Some("Too old.".into()),
        }
        found
    });
    let review = Orchestration::ReviewLoop {
        author: claude(),
        reviewer: codex(),
        max_rounds: 1,
    };
    let cases = [
        (missing, harness_install_hint(HarnessKind::Codex)),
        (signed_out, harness_login_hint(HarnessKind::Codex)),
        (broken, "Too old."),
    ];
    for (found, advice) in cases {
        world.inbox.send(Msg::Harnesses(found)).unwrap();
        for orchestration in [orchestrator(SpawnLimits::default()), review.clone()] {
            let create = Request::CreateThread {
                project,
                title: None,
                orchestration,
                prompt: "go".into(),
                images: vec![],
                worktree: false,
            };
            let why = world.call(create).await.unwrap_err().message;
            assert!(why.contains("Codex") && why.contains(advice), "{why}");
        }
    }
    assert!(world.state().threads.is_empty());
    world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    world.settled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_says_whether_it_is_a_git_repository() {
    let world = World::new(script(|_| async { Completed })).await;
    let repo = world.project_at(&repository(world.dir.path())).await;
    let plain = world.project().await;
    let is_git = |id| world.state().projects[&id].is_git;
    world.check_replica().await;
    assert!(is_git(repo) && !is_git(plain));

    let git = |path: &str| {
        let init = std::process::Command::new("git")
            .args(["init", "-q", path])
            .status();
        assert!(init.unwrap().success());
    };
    let path = world.state().projects[&plain].path.clone();
    git(&path);
    let thread = world
        .thread_in(plain, Orchestration::Solo { agent: claude() }, "go")
        .await;
    world
        .until("the repository", |s| {
            s.projects[&plain].is_git.then_some(())
        })
        .await;
    world.settled().await;
    std::fs::remove_dir_all(format!("{path}/.git")).unwrap();
    world
        .send(world.state().threads[&thread].lead, "again")
        .await;
    world
        .until("it to be gone", |s| {
            (!s.projects[&plain].is_git).then_some(())
        })
        .await;

    // Also what changed while no daemon ran.
    world.settled().await;
    let dir = world.stop().await;
    git(&path);
    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    world
        .until("the repository", |s| {
            s.projects[&plain].is_git.then_some(())
        })
        .await;
}

/// A harness that is killed, or an adapter that breaks its promise.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_harness_leaves_unfinished_is_closed_when_its_turn_is_over() {
    let world = World::new(script(|turn| async move {
        let key = turn.key("text");
        let body = ItemBody::Text {
            text: "half a ".into(),
        };
        turn.emit(Event::Item {
            key: key.clone(),
            agent: None,
            body,
            streaming: true,
        })
        .await;
        turn.emit(Event::Delta {
            key,
            text: "sentence".into(),
        })
        .await;
        turn.call(None, "build", ToolStatus::Running).await;
        match turn.prompt.as_str() {
            "leave" => Completed,
            "vanish" => Failed {
                message: VANISH.into(),
            },
            _ => std::future::pending().await,
        }
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "leave")
        .await;
    let lead = world.state().threads[&thread].lead;
    world.settled().await;
    world.send(lead, "vanish").await;
    world.settled().await;
    world.send(lead, "work until stopped").await;
    let building = |s: &State| s.agents[&lead].activity.is_some().then_some(());
    world.until("the call", building).await;
    world
        .call(Request::Interrupt { agent: lead })
        .await
        .unwrap();
    world.settled().await;

    let (mut texts, mut calls) = (0, 0);
    for item in world.transcript(thread).await {
        assert!(!item.streaming, "{item:?}");
        match item.body {
            ItemBody::Text { text } => {
                assert_eq!(text, "half a sentence");
                texts += 1;
            }
            ItemBody::Tool(call) => {
                assert_eq!(call.status, ToolStatus::Cancelled);
                assert!(item.ended_at.is_some());
                calls += 1;
            }
            _ => {}
        }
    }
    assert_eq!((texts, calls), (3, 3));
    world.check_replica().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wait_for_an_answer_is_not_part_of_a_tool_call() {
    let go = Arc::new(Notify::new());
    let world = World::new(script({
        let go = go.clone();
        move |turn| {
            let go = go.clone();
            async move {
                let ask = async |call: Option<&str>| {
                    let title = "make".into();
                    let body = RequestBody::Approval {
                        title,
                        detail: None,
                        always: None,
                    };
                    turn.ask_about(call.map(|c| turn.key(c)), body).await;
                    go.notified().await;
                };
                use ToolStatus::*;
                turn.call(None, "allowed twice", Running).await;
                ask(Some("allowed twice")).await;
                ask(Some("allowed twice")).await;
                turn.call(None, "allowed twice", Ok).await;
                // Not every harness says that it was the user who stopped the call.
                turn.call(None, "denied", Running).await;
                ask(Some("denied")).await;
                turn.call(None, "denied", Failed).await;
                turn.call(None, "declined by a rule", Running).await;
                turn.call(None, "declined by a rule", Declined).await;
                turn.call(None, "not named", Running).await;
                ask(None).await;
                turn.call(None, "not named", Ok).await;
                Completed
            }
        }
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let item = async |name: &str| {
        let named = |i: &Item| matches!(&i.body, ItemBody::Tool(c) if c.name == name);
        world
            .transcript(thread)
            .await
            .into_iter()
            .find(named)
            .unwrap()
    };
    let wait = Duration::from_millis(200);
    // The user takes a while to answer, and the call a while to run.
    let answer = async |answer: Answer| {
        let open = |s: &State| s.requests.values().next().cloned();
        let request = world.until("the request", open).await;
        tokio::time::sleep(wait).await;
        world
            .call(Request::Answer {
                request: request.id,
                answer,
            })
            .await
            .unwrap();
        let closed = |s: &State| (!s.requests.contains_key(&request.id)).then_some(());
        world.until("it to close", closed).await;
        request.item
    };
    let allow = || Answer::Allow { always: false };

    let about = answer(allow()).await;
    let first = item("allowed twice").await;
    assert_eq!(about, Some(first.id));
    let started = first
        .started_at
        .expect("clients see it while the call runs");
    assert!(started.since(first.at) >= wait && first.ended_at.is_none());
    go.notify_one();
    assert_eq!(answer(allow()).await, Some(first.id));
    tokio::time::sleep(wait).await;
    go.notify_one();

    let denied = answer(Answer::Deny { reason: None }).await;
    assert_eq!(denied, Some(item("denied").await.id));
    go.notify_one();
    assert_eq!(answer(allow()).await, None);
    go.notify_one();
    world.settled().await;

    let twice = item("allowed twice").await;
    let (last, ended) = (twice.started_at.unwrap(), twice.ended_at.unwrap());
    assert!(last.since(started) >= wait, "the last answer counts");
    assert!(ended.since(last) >= wait);
    for name in ["denied", "declined by a rule"] {
        let item = item(name).await;
        assert_eq!((item.started_at, item.ended_at), (None, None), "{name}");
    }
    let unnamed = item("not named").await;
    assert_eq!(unnamed.started_at, None);
    assert!(unnamed.ended_at.unwrap().since(unnamed.at) >= wait);
    world.check_replica().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_says_when_it_was_over() {
    let world = World::new(script(|turn| async move {
        let call = async |name: &str, status| turn.call(None, name, status).await;
        call("cut off", ToolStatus::Running).await;
        call("only its outcome", ToolStatus::Ok).await;
        call("slow", ToolStatus::Running).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        call("slow", ToolStatus::Failed).await;
        tokio::time::sleep(Duration::from_millis(1000)).await;
        call("slow", ToolStatus::Failed).await;
        turn.say("told").await;
        std::future::pending().await
    }))
    .await;
    let thread = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let took = |items: Vec<Item>, name: &str| {
        let named = |i: &Item| matches!(&i.body, ItemBody::Tool(c) if c.name == name);
        let item = items.into_iter().find(named).unwrap();
        item.ended_at.map(|end| end.since(item.at).as_millis())
    };
    let told = async {
        loop {
            let items = world.transcript(thread).await;
            let last = |i: &Item| matches!(&i.body, ItemBody::Text { text } if text == "told");
            if items.iter().any(last) {
                return items;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let items = tokio::time::timeout(PATIENCE, told).await.unwrap();
    let slow = took(items.clone(), "slow").expect("it was seen to end");
    // The hub can be late for either end.
    assert!((200..1400).contains(&slow), "{slow} ms");
    assert_eq!(took(items.clone(), "only its outcome"), None);
    assert_eq!(took(items, "cut off"), None);

    let world = World::with(world.stop().await, full(), script(|_| async { Completed })).await;
    let items = world.transcript(thread).await;
    assert_eq!(took(items.clone(), "cut off"), None);
    assert_eq!(took(items, "slow"), Some(slow));
}

fn choose(agent: AgentId, model: &str) -> Request {
    Request::SetAgent {
        agent,
        model: Setting::Set(model.into()),
        effort: Setting::Keep,
        permission: None,
    }
}

/// Says which model each turn runs on.
fn tells_its_model() -> Script {
    script(|turn| async move {
        turn.say(turn.launch.spec.model.as_deref().unwrap_or("default"))
            .await;
        Completed
    })
}

async fn said(world: &World, thread: hush_core::ids::ThreadId) -> Vec<String> {
    let items = world.transcript(thread).await.into_iter();
    let text = |i: Item| match i.body {
        ItemBody::Text { text } => Some(text),
        _ => None,
    };
    items.filter_map(text).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_chosen_while_a_session_starts_holds_for_its_first_turn() {
    let world = World::new(tells_its_model()).await;
    let held = world.starts.lock().await;
    let first = AgentSpec {
        model: Some("old".into()),
        ..claude()
    };
    let thread = world
        .thread(Orchestration::Solo { agent: first }, "go")
        .await;
    let same = world
        .thread(Orchestration::Solo { agent: claude() }, "go")
        .await;
    let lead = |thread| world.state().threads[&thread].lead;
    let (lead, same_lead) = (lead(thread), lead(same));
    let launched = async {
        while world.launches.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(PATIENCE, launched)
        .await
        .expect("they never started");

    world.call(choose(lead, "newer")).await.unwrap();
    world.call(choose(lead, "newest")).await.unwrap();
    // Back to what it was started with, so there is nothing to tell.
    world.call(choose(same_lead, "other")).await.unwrap();
    let back = Request::SetAgent {
        agent: same_lead,
        model: Setting::Default,
        effort: Setting::Keep,
        permission: None,
    };
    world.call(back).await.unwrap();
    // This would need another session, so it is refused as in any other turn.
    let lower = Request::SetAgent {
        agent: lead,
        model: Setting::Set("sneaked in".into()),
        effort: Setting::Keep,
        permission: Some(Permission::Plan),
    };
    assert_eq!(
        world.call(lower).await.unwrap_err().code,
        ErrorCode::Conflict
    );
    drop(held);
    world.settled().await;

    assert_eq!(said(&world, thread).await, ["newest"]);
    assert_eq!(said(&world, same).await, ["default"]);
    assert_eq!(
        *world.chosen.lock().unwrap(),
        [(Some("newest".into()), None)]
    );
    let spec = world.state().agents[&lead].spec.clone();
    assert_eq!(
        (spec.model.as_deref(), spec.permission),
        (Some("newest"), Permission::Full)
    );

    // A choice that changes nothing is not passed on, one that does is, once.
    world.call(choose(lead, "newest")).await.unwrap();
    world.call(choose(lead, "last")).await.unwrap();
    world.send(lead, "again").await;
    world.settled().await;
    assert_eq!(said(&world, thread).await, ["newest", "last"]);
    assert_eq!(world.chosen.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_chosen_while_a_start_fails_holds_for_the_next_one() {
    let world = World::new(tells_its_model()).await;
    let held = world.starts.lock().await;
    let buggy = AgentSpec {
        model: Some(BUGGY.into()),
        ..claude()
    };
    let thread = world
        .thread(Orchestration::Solo { agent: buggy }, "go")
        .await;
    let lead = world.state().threads[&thread].lead;
    world.call(choose(lead, "good")).await.unwrap();
    drop(held);
    world.settled().await;
    let agent = world.state().agents[&lead].clone();
    assert_eq!(
        (agent.status, agent.spec.model.as_deref()),
        (AgentStatus::Failed, Some("good"))
    );

    world.send(lead, "again").await;
    world.settled().await;
    assert_eq!(said(&world, thread).await, ["good"]);
    let launched: Vec<_> = world
        .launches
        .lock()
        .unwrap()
        .iter()
        .map(|l| l.spec.model.clone())
        .collect();
    assert_eq!(launched, [Some(BUGGY.into()), Some("good".into())]);
    assert!(
        world.chosen.lock().unwrap().is_empty(),
        "it was started with it"
    );
}

/// The adapter's notice is its own. This is about what hush says the agent runs on.
#[tokio::test(flavor = "multi_thread")]
async fn a_choice_the_harness_refuses_does_not_stay() {
    let refuse = Arc::new(Notify::new());
    let world = World::new(script({
        let refuse = refuse.clone();
        move |turn| {
            let refuse = refuse.clone();
            async move {
                refuse.notified().await;
                let choice = |model: &str| ModelChoice {
                    model: Some(model.into()),
                    effort: Some(Effort::High),
                };
                let (asked, using) = (choice("bad"), choice("old"));
                turn.emit(Event::Refused { asked, using }).await;
                Completed
            }
        }
    }))
    .await;
    let old = AgentSpec {
        model: Some("old".into()),
        effort: Some(Effort::High),
        ..claude()
    };
    let thread = world.thread(Orchestration::Solo { agent: old }, "go").await;
    let lead = world.state().threads[&thread].lead;
    let model = || world.state().agents[&lead].spec.model.clone().unwrap();
    let working = |s: &State| (s.agents[&lead].status == AgentStatus::Working).then_some(());
    world.until("the session", working).await;

    world.call(choose(lead, "bad")).await.unwrap();
    refuse.notify_one();
    world.settled().await;
    assert_eq!(model(), "old");
    assert_eq!(world.state().agents[&lead].spec.effort, Some(Effort::High));

    // Asked again it is passed on again. The refusal then comes after another choice.
    world.send(lead, "again").await;
    world.until("the session", working).await;
    world.call(choose(lead, "bad")).await.unwrap();
    world.call(choose(lead, "good")).await.unwrap();
    refuse.notify_one();
    world.settled().await;
    assert_eq!(model(), "good");
    let chosen = world.chosen.lock().unwrap().clone();
    let chosen: Vec<_> = chosen
        .iter()
        .map(|(model, _)| model.as_deref().unwrap())
        .collect();
    assert_eq!(chosen, ["bad", "bad", "good"]);
}
