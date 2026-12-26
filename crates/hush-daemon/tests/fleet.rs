//! Machines without a daemon, jobs on them and their configuration, over a fake ssh.

mod support;

use hush_core::{
    agent::*, event::Event, fleet::*, harness::Permission, ids::*, orchestration::*,
    request::Answer, state::State, sync::StepState, transcript::*,
};
use hush_harness::TurnOutcome::Completed;
use hush_protocol::*;
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use support::fake_ssh::{self, Machine};
use support::*;

async fn add(world: &World, machine: &Machine) -> MachineId {
    let link = MachineLink::Ssh {
        destination: machine.name.clone(),
        port: None,
    };
    let add = Request::AddMachine {
        name: Some("worker".into()),
        link,
        accepts_jobs: true,
    };
    let Response::Machine { machine } = world.call(add).await.unwrap() else {
        panic!("no machine")
    };
    let ready = |s: &hush_core::state::State| {
        let m = s.machines.get(&machine)?;
        (m.status == MachineStatus::Online && m.info.is_some()).then_some(())
    };
    world.until("the machine to be measured", ready).await;
    machine
}

fn plan_of(machine: MachineId) -> Request {
    Request::PlanSync {
        machines: vec![machine],
        configuration: None,
    }
}

fn job(argv: &[&str], fetch: &[&str], timeout_secs: u32) -> AgentTool {
    AgentTool::RunJob {
        machine: None,
        argv: argv.iter().map(|a| a.to_string()).collect(),
        count: Some(1),
        fetch: fetch.iter().map(|f| f.to_string()).collect(),
        timeout_secs: Some(timeout_secs),
    }
}

/// An agent that calls one tool when told to go, and repeats whatever it hears.
fn caller(tool: AgentTool) -> Script {
    script(move |turn| {
        let tool = tool.clone();
        async move {
            let text = match turn.prompt.contains("go") {
                true => match turn.tool(tool).await {
                    Ok(text) => format!("ok: {text}"),
                    Err(text) => format!("error: {text}"),
                },
                false => format!("heard: {}", turn.prompt),
            };
            turn.say(&text).await;
            Completed
        }
    })
}

async fn said(world: &World, thread: ThreadId) -> Vec<String> {
    let items = world.transcript(thread).await;
    let text = |i: Item| match i.body {
        ItemBody::Text { text } => Some(text),
        _ => None,
    };
    items.into_iter().filter_map(text).collect()
}

fn solo(permission: Permission) -> Orchestration {
    let agent = AgentSpec {
        permission,
        ..claude()
    };
    Orchestration::Solo { agent }
}

async fn in_repo(world: &World, mode: Orchestration) -> ThreadId {
    let repo = repository(world.dir.path());
    let project = world.project_at(&repo).await;
    world.thread_in(project, mode, "go").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_is_measured_watched_and_removed() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let worker = Machine::new();
    let id = add(&world, &worker).await;
    // Adding it twice changes the entry instead of adding another.
    assert_eq!(add(&world, &worker).await, id);
    assert_eq!(world.state().machines.len(), 2);

    let samples = |id| {
        let seen = world.seen.lock().unwrap();
        seen.samples.iter().filter(|s| s.machine == id).count()
    };
    assert_eq!(samples(id), 0, "nobody was looking");
    world.call(Request::WatchFleet { on: true }).await.unwrap();
    for _ in 0..200 {
        if samples(id) >= 3 && samples(here()) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(samples(id) >= 3 && samples(here()) >= 2);

    let thread = world.thread(solo(Permission::Full), "go").await;
    world.settled().await;
    let status = said(&world, thread).await.remove(0);
    assert!(
        status.contains("worker: ") && status.contains("here (you run here)"),
        "{status}"
    );

    worker.refuse("Permission denied (publickey).");
    let link = MachineLink::Ssh {
        destination: worker.name.clone(),
        port: None,
    };
    let again = Request::AddMachine {
        name: None,
        link,
        accepts_jobs: true,
    };
    assert!(world.call(again).await.is_err());
    world
        .call(Request::RemoveMachine { machine: id })
        .await
        .unwrap();
    assert!(
        world
            .call(Request::RemoveMachine { machine: here() })
            .await
            .is_err()
    );
    world.check_replica().await;
    assert_eq!(world.state().machines.len(), 1);
}

/// The fake machine is this one, so its daemon would call itself the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_has_one_id_with_or_without_a_daemon() {
    let worker = Machine::new();
    let host = hush_fleet::ssh::Host::new(&worker.name, None).unwrap();
    let (id, name) = hush_daemon::machine::identify(&host).await.unwrap();
    assert_eq!(
        (id, name),
        (
            hush_daemon::machine::id("none"),
            hush_daemon::machine::name()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_runs_on_the_least_busy_machine_and_brings_files_back() {
    let run = ["sh", "-c", "cat file.txt; echo made there > out.txt"];
    let world = World::new(caller(job(&run, &["out.txt"], 45))).await;
    let worker = Machine::new();
    let id = add(&world, &worker).await;
    let thread = in_repo(&world, solo(Permission::Full)).await;
    world.settled().await;

    let said = said(&world, thread).await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("ok: ") && said[0].contains("exited with code 0"),
        "{said:?}"
    );
    assert!(said[0].contains("hello"), "{said:?}");
    let made = std::fs::read_to_string(world.dir.path().join("repo/out.txt")).unwrap();
    assert_eq!(made, "made there\n");
    let job = world.state().jobs.values().next().unwrap().clone();
    assert_eq!(
        (job.machine, &job.state),
        (id, &JobState::Exited { code: 0 })
    );
    assert_eq!(job.cores.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_job_reports_later_and_its_output_can_be_followed() {
    let run = [
        "sh",
        "-c",
        "for i in 1 2 3 4 5 6; do echo läuft $i; sleep 0.1; done; exit 3",
    ];
    let world = World::new(caller(job(&run, &[], 0))).await;
    let worker = Machine::new();
    add(&world, &worker).await;
    let thread = in_repo(&world, solo(Permission::Full)).await;
    let id = world
        .until("the job", |s| s.jobs.keys().next().copied())
        .await;
    let from = |offset| Request::JobOutput { job: id, offset };
    let Response::JobOutput {
        offset: 0,
        mut text,
        ..
    } = world.call(from(0)).await.unwrap()
    else {
        panic!("no output")
    };
    let over = |s: &hush_core::state::State| s.jobs[&id].state.is_over().then_some(());
    world.until("the job to end", over).await;
    world.settled().await;

    let said = said(&world, thread).await;
    assert!(said[0].contains("still running"), "{said:?}");
    assert!(
        said[1].starts_with("heard: ") && said[1].contains("code 3"),
        "{said:?}"
    );

    // What was pushed continues what was read, and equals the file.
    for (job, offset, more) in &world.seen.lock().unwrap().output {
        assert_eq!((*job, *offset), (id, text.len() as u64));
        text.push_str(more);
    }
    let Response::JobOutput {
        text: all,
        done: true,
        ..
    } = world.call(from(0)).await.unwrap()
    else {
        panic!("not done")
    };
    assert_eq!(text, all);
    assert!(all.contains("läuft 6"), "{all}");
    // Starting inside a character skips to the next one.
    let inside = all.find('ä').unwrap() as u64 + 1;
    let Response::JobOutput { offset, text, .. } = world.call(from(inside)).await.unwrap() else {
        panic!("no output")
    };
    assert_eq!(text, all[offset as usize..]);
}

#[tokio::test]
async fn closing_job_output_during_a_read_stays_closed_until_reopened() {
    use hush_daemon::hub::{Caller, Msg};
    use tokio::sync::{mpsc, oneshot};

    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let dir = world.dir.path();
    let command = "until test -f first; do sleep 0.02; done; echo début; \
                   until test -f last; do sleep 0.02; done; echo fin";
    let run = Request::RunJob(RunJob {
        machine: here(),
        agent: None,
        cwd: dir.display().to_string(),
        argv: vec!["sh".into(), "-c".into(), command.into()],
        cores: None,
        fetch: vec![],
    });
    let Response::Job { job } = world.call(run).await.unwrap() else {
        panic!("no job")
    };
    let job = job.id;
    let open = Request::JobOutput { job, offset: 0 };
    let close = Request::CloseJobOutput { job };
    let conn = 2;
    let caller = Caller::User;
    let connect = || {
        let (pushes, incoming) = mpsc::channel(32);
        let (reply, _) = oneshot::channel();
        world
            .inbox
            .send(Msg::Connect {
                conn,
                caller,
                resume: None,
                pushes,
                reply,
            })
            .unwrap();
        incoming
    };
    let follow = || {
        let (reply, answer) = oneshot::channel();
        let request = open.clone();
        world
            .inbox
            .send(Msg::Call {
                conn,
                caller,
                request,
                reply,
            })
            .unwrap();
        answer
    };
    let mut other = connect();
    follow().await.unwrap().unwrap();

    // On this single-thread runtime no read can report back until the next await.
    let first = world.ask(open.clone());
    let second = world.ask(open.clone());
    world.call(close.clone()).await.unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    std::fs::write(dir.join("first"), []).unwrap();
    let output = async {
        loop {
            if let Push::JobOutput { offset, text, .. } = other.recv().await.unwrap() {
                return (offset, text);
            }
        }
    };
    let first = tokio::time::timeout(PATIENCE, output).await.unwrap();
    assert_eq!(first, (0, "début\n".into()));
    world.check_replica().await;
    assert!(world.seen.lock().unwrap().output.is_empty());

    let old = world.ask(open.clone());
    let closed = world.ask(close);
    let reopened = world.ask(open.clone());
    let late = follow();
    world.inbox.send(Msg::Disconnect { conn }).unwrap();
    // Reuse its id so a leaked watch would be visible on the new connection.
    let mut fresh = connect();
    late.await.unwrap().unwrap();
    old.await.unwrap().unwrap();
    closed.await.unwrap().unwrap();
    let Response::JobOutput {
        offset: 0,
        text,
        done: false,
    } = reopened.await.unwrap().unwrap()
    else {
        panic!("no output")
    };
    assert_eq!(text, "début\n");
    std::fs::write(dir.join("last"), []).unwrap();
    world
        .until("the job to end", |s| {
            s.jobs[&job].state.is_over().then_some(())
        })
        .await;
    assert_eq!(
        world.seen.lock().unwrap().output,
        [(job, text.len() as u64, "fin\n".into())]
    );
    while let Ok(push) = fresh.try_recv() {
        assert!(!matches!(push, Push::JobOutput { .. }));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_needs_the_same_consent_as_any_command() {
    for (permission, answer, expected) in [
        (
            Permission::Ask,
            Some(Answer::Allow { always: false }),
            "exited with code 0",
        ),
        (
            Permission::AcceptEdits,
            Some(Answer::Deny {
                reason: Some("not now".into()),
            }),
            "not now",
        ),
        (Permission::Plan, None, "not in the Plan permission mode"),
    ] {
        let world = World::new(caller(job(&["touch", "ran"], &["ran"], 45))).await;
        let worker = Machine::new();
        add(&world, &worker).await;
        let thread = in_repo(&world, solo(permission)).await;
        if let Some(answer) = answer {
            let open = |s: &hush_core::state::State| s.requests.keys().next().copied();
            let request = world.until("the question", open).await;
            let asked = format!("{:?}", world.state().requests[&request].body);
            assert!(asked.contains(r#"Copy back \"ran\"."#), "{asked}");
            assert!(world.state().jobs.is_empty(), "it ran before the answer");
            world
                .call(Request::Answer { request, answer })
                .await
                .unwrap();
        }
        world.settled().await;
        let said = said(&world, thread).await;
        assert!(said[0].contains(expected), "{permission:?}: {said:?}");
        let ran = world.dir.path().join("repo/ran").exists();
        assert_eq!(ran, permission == Permission::Ask);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_an_agent_ends_its_job_and_leaves_it_alone() {
    // In a tool call that waits for the job, and after a turn, when the result would wake it.
    for (timeout_secs, turns) in [(45, 0), (0, 1)] {
        stop_with_a_job(timeout_secs, turns).await;
    }
}

async fn stop_with_a_job(timeout_secs: u32, turns: usize) {
    let world = World::new(caller(job(&["sleep", "600"], &[], timeout_secs))).await;
    let worker = Machine::new();
    add(&world, &worker).await;
    let thread = in_repo(&world, solo(Permission::Full)).await;
    let running = |s: &hush_core::state::State| {
        let job = s.jobs.values().find(|j| j.state == JobState::Running)?;
        let over = s.agents.values().all(|a| a.status == AgentStatus::Done);
        (over == (turns > 0)).then_some(job.id)
    };
    let id = world.until("the job to run", running).await;
    world.call(Request::StopThread { thread }).await.unwrap();
    let state = world.until("the job to end", |s| {
        let state = &s.jobs[&id].state;
        state.is_over().then(|| state.clone())
    });
    assert_eq!(state.await, JobState::Cancelled);
    world.settled().await;
    assert_eq!(said(&world, thread).await.len(), turns);
}

/// A call can arrive as the turn ends. Answering must not leave the agent "at work".
#[tokio::test(flavor = "multi_thread")]
async fn a_question_asked_after_the_turn_leaves_the_agent_at_rest() {
    let world = World::new(script(|_| async { Completed })).await;
    let worker = Machine::new();
    add(&world, &worker).await;
    let thread = in_repo(&world, solo(Permission::Ask)).await;
    world.settled().await;
    let lead = world.state().threads[&thread].lead;
    let answer = async {
        let open = |s: &hush_core::state::State| s.requests.keys().next().copied();
        let request = world.until("the question", open).await;
        let answer = Answer::Deny { reason: None };
        world
            .call(Request::Answer { request, answer })
            .await
            .unwrap();
    };
    let (refused, ()) = tokio::join!(world.late_call(lead, job(&["true"], &[], 45)), answer);
    assert!(refused.unwrap_err().contains("did not allow"));
    world.check_replica().await;
    assert_eq!(world.state().agents[&lead].status, AgentStatus::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_claim_outlives_turns_and_restarts_while_an_agents_does_not() {
    let claim = AgentTool::ClaimCores {
        machine: None,
        count: Some(2),
        cores: None,
        prefer: None,
        reason: Some("tests".into()),
    };
    let world = World::new(caller(claim)).await;
    let thread = world.thread(solo(Permission::Full), "go").await;
    world.settled().await;
    assert!(said(&world, thread).await[0].starts_with("ok: You hold cores"));
    assert!(world.state().leases.is_empty());

    let agent = world.state().threads[&thread].lead;
    let give = Request::ClaimCores {
        agent,
        machine: here(),
        request: CoreRequest::Exact {
            cores: "0-1".parse().unwrap(),
        },
        reason: None,
    };
    world.call(give).await.unwrap();
    world.send(agent, "go again").await;
    world.settled().await;
    let said = said(&world, thread).await;
    assert!(
        said[1].starts_with("error: The user gave you cores 0-1"),
        "{said:?}"
    );
    let dir = world.stop().await;
    let world = World::with(dir, full(), caller(AgentTool::FleetStatus)).await;
    assert_eq!(world.state().leases.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_is_planned_shown_and_applied_to_a_worker() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let worker = Machine::new();
    // The only harness there, and it only knows its version.
    worker.install("claude", "#!/bin/sh\necho '2.1.0 (Claude Code)'\n");
    let id = add(&world, &worker).await;

    let nothing = world.call(plan_of(id)).await;
    assert_eq!(nothing.unwrap_err().code, ErrorCode::NotFound);
    let set = |toml: &str, base: Option<String>| Request::SetManifest {
        toml: toml.into(),
        base,
    };
    assert!(world.call(set("skills = 3", None)).await.is_err());
    let toml = "version = 1\n[skills]\ninclude = [\"tidy\"]\n";
    let skill = world.dir.path().join("config/skills/tidy");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: tidy\ndescription: Tidy up.\n---\n",
    )
    .unwrap();
    let Response::Manifest { revision, .. } = world.call(set(toml, None)).await.unwrap() else {
        panic!("no manifest")
    };
    let stale = world.call(set(toml, Some("older".into()))).await;
    assert_eq!(stale.unwrap_err().code, ErrorCode::Conflict);
    world.call(set(toml, Some(revision))).await.unwrap();

    let plan = async || match world.call(plan_of(id)).await {
        Ok(Response::SyncPlan(plan)) => plan,
        other => panic!("{other:?}"),
    };
    let old = plan().await;
    let new = plan().await;
    assert_eq!(old.machines, new.machines);
    let changes = &new.machines[0].changes;
    assert!(
        new.machines[0].error.is_none() && !changes.is_empty(),
        "{new:?}"
    );
    let home = worker.home.display().to_string();
    for change in changes {
        let inside = change.target.starts_with(&home) || change.target.starts_with('~');
        assert!(inside, "it would leave the test's folder: {change:?}");
    }
    let refused = world.call(apply(old.id)).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Outdated);
    let (_, mut pushes) = world.fresh(None).await;
    world.call(apply(new.id.clone())).await.unwrap();
    // By the time of the answer the run is on its way to every client.
    let mut sent = std::iter::from_fn(|| pushes.try_recv().ok());
    let begun = |push: Push| match push {
        Push::Event(event) => matches!(event.event, Event::Sync { run } if run.plan == new.id),
        _ => false,
    };
    assert!(sent.any(begun), "answered before the run was shown");
    let done = ended(&world).await;
    let steps: Vec<_> = done.steps.iter().map(|s| (&s.change, &s.state)).collect();
    let expected: Vec<_> = changes.iter().map(|c| (&c.id, &StepState::Done)).collect();
    assert_eq!(steps, expected);
    assert!(plan().await.machines[0].changes.is_empty());
    let twice = world.call(apply(new.id)).await;
    assert_eq!(
        twice.unwrap_err().code,
        ErrorCode::Outdated,
        "a plan is applied once"
    );
    world.check_replica().await;
}

/// Jobs and samples of a machine go over its link, so a second address must not take over.
/// All fake machines are this one, so two of them are one machine with two addresses.
#[tokio::test(flavor = "multi_thread")]
async fn another_address_of_a_known_machine_is_refused() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let (worker, other) = (Machine::new(), Machine::new());
    let id = add(&world, &worker).await;
    let before = world.state().machines[&id].link.clone();
    let link = MachineLink::Ssh {
        destination: other.name.clone(),
        port: None,
    };
    let again = Request::AddMachine {
        name: Some("other".into()),
        link,
        accepts_jobs: false,
    };
    let refused = world.call(again).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(
        refused.message.contains("the same machine as worker"),
        "{refused:?}"
    );
    assert!(refused.message.contains(&worker.name), "{refused:?}");
    world.check_replica().await;
    let known = world.state().machines[&id].clone();
    assert_eq!(
        (known.link, &*known.name, known.accepts_jobs),
        (before, "worker", true)
    );
}

/// Reading a log can take long, on a slow or sleeping disk. Here it is a pipe that nobody
/// writes to.
#[tokio::test(flavor = "multi_thread")]
async fn a_log_that_is_slow_to_read_does_not_hold_up_the_daemon() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let worker = Machine::new();
    let machine = add(&world, &worker).await;
    let cwd = repository(world.dir.path()).display().to_string();
    let run = Request::RunJob(RunJob {
        machine,
        agent: None,
        cwd,
        argv: vec!["true".into()],
        cores: None,
        fetch: vec![],
    });
    let Response::Job { job } = world.call(run).await.unwrap() else {
        panic!("no job")
    };
    let over = |s: &hush_core::state::State| s.jobs.get(&job.id)?.state.is_over().then_some(());
    world.until("the job to end", over).await;
    let log = world.dir.path().join(format!("data/jobs/{}.log", job.id));
    std::fs::remove_file(&log).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&log).status();
    assert!(made.unwrap().success());

    let output = world.ask(Request::JobOutput {
        job: job.id,
        offset: 0,
    });
    world.call(Request::GetManifest).await.unwrap();
    // Lets the reader go.
    let write = move || std::fs::OpenOptions::new().write(true).open(log).map(drop);
    tokio::task::spawn_blocking(write).await.unwrap().unwrap();
    output.await.unwrap().unwrap();
}

/// The folder of the link may be on another file system, or one that cannot be written to.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_manifest_is_saved_where_the_link_leads() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let (config, dotfiles) = (
        world.dir.path().join("config"),
        world.dir.path().join("dotfiles"),
    );
    for dir in [&config, &dotfiles] {
        std::fs::create_dir(dir).unwrap();
    }
    std::fs::write(dotfiles.join("mine.toml"), "version = 1\n").unwrap();
    symlink(dotfiles.join("mine.toml"), config.join("fleet.toml")).unwrap();
    let allow = |mode| std::fs::set_permissions(&config, PermissionsExt::from_mode(mode)).unwrap();
    allow(0o500);
    let toml = "version = 1\n[skills]\ninclude = [\"tidy\"]\n";
    let set = Request::SetManifest {
        toml: toml.into(),
        base: None,
    };
    let saved = world.call(set).await;
    allow(0o700);
    saved.unwrap();
    assert_eq!(
        std::fs::read_to_string(dotfiles.join("mine.toml")).unwrap(),
        toml
    );
    assert!(config.join("fleet.toml").is_symlink());
    assert_eq!(
        std::fs::read_dir(&dotfiles).unwrap().count(),
        1,
        "a working file was left"
    );
}

/// A daemon whose own machine is the fake one, and which knows some others.
async fn living_on(
    worker: &Machine,
    dir: Arc<tempfile::TempDir>,
    others: Vec<(MachineId, &str, MachineLink)>,
    script: Script,
) -> World {
    let mut store = hush_store::Store::open(dir.path().join("hush.db")).unwrap();
    let own = MachineLink::Ssh {
        destination: worker.name.clone(),
        port: None,
    };
    for (id, name, link) in [(here(), "here", own)].into_iter().chain(others) {
        let machine = hush_core::fleet::Machine {
            id,
            name: name.into(),
            link,
            accepts_jobs: true,
            info: None,
            status: MachineStatus::Online,
            harnesses: vec![],
        };
        store
            .commit(vec![hush_core::event::Event::Machine { machine }])
            .unwrap();
    }
    drop(store);
    World::with(dir, full(), script).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refreshed_pick_only_changes_the_reviewed_machine() {
    let (first, second) = (Machine::new(), Machine::new());
    let mine = "[mcp_servers.web]\ncommand = \"mine\"\n";
    for machine in [&first, &second] {
        machine.install("codex", "#!/bin/sh\necho 'codex-cli 1.0.0'\n");
        std::fs::create_dir(machine.home.join(".codex")).unwrap();
        std::fs::write(machine.home.join(".codex/config.toml"), mine).unwrap();
    }
    let other = MachineId::new();
    let link = MachineLink::Ssh {
        destination: second.name.clone(),
        port: None,
    };
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let world = living_on(
        &first,
        dir,
        vec![(other, "other", link)],
        caller(AgentTool::FleetStatus),
    )
    .await;
    let plan = async |machines| {
        let configuration = sync::Configuration {
            manifest:
                "version = 1\n[mcp.web]\ncommand = \"shared\"\n[instructions]\nfile = \"all.md\"\n"
                    .into(),
            instructions: Some("Be brief.\n".into()),
            skills: vec![],
        };
        let request = Request::PlanSync {
            machines,
            configuration: Some(configuration),
        };
        let Response::SyncPlan(plan) = world.call(request).await.unwrap() else {
            panic!("no plan")
        };
        for part in &plan.machines {
            assert_eq!(part.error, None);
            assert_eq!(part.changes.len(), 2, "{part:?}");
            for change in &part.changes {
                assert!(
                    matches!(
                        change.target.as_str(),
                        "~/.codex/config.toml" | "~/.codex/AGENTS.md"
                    ),
                    "{change:?}"
                );
            }
        }
        plan
    };
    let old = plan(vec![here(), other]).await;
    let mut picks = sync::Picks::default();
    picks.set(&old.machines[0], "mcp/codex/web", true);
    let new = plan(vec![other, here()]).await;
    picks.refresh(old.machines.iter(), new.machines.iter());
    let reviewed = picks.review(&new);
    assert_eq!(reviewed.counts, [(other, 1), (here(), 2)]);
    assert_eq!(reviewed.kept, 1);
    let request = |plan| Request::ApplySync {
        plan,
        picked: reviewed.picked.clone(),
    };
    assert_eq!(
        world.call(request(old.id)).await.unwrap_err().code,
        ErrorCode::Outdated
    );
    world.call(request(new.id)).await.unwrap();
    let run = ended(&world).await;
    for (machine, count) in reviewed.counts {
        let done = run
            .steps
            .iter()
            .filter(|s| s.machine == machine && s.state == StepState::Done);
        assert_eq!(done.count(), count, "{run:?}");
    }
    let skipped = run
        .steps
        .iter()
        .filter(|s| matches!(s.state, StepState::Skipped { .. }));
    assert_eq!(
        skipped
            .map(|s| (s.machine, s.change.as_str()))
            .collect::<Vec<_>>(),
        [(other, "mcp/codex/web")]
    );
    let read = |m: &Machine, file: &str| {
        std::fs::read_to_string(m.home.join(".codex").join(file)).unwrap()
    };
    assert!(read(&first, "config.toml").contains("shared"));
    assert_eq!(read(&second, "config.toml"), mine);
    for machine in [&first, &second] {
        assert!(read(machine, "AGENTS.md").contains("Be brief."));
    }
}

/// A daemon whose own machine is the fake one, with Claude Code 1.0.0 from an npm that takes
/// its time, and a manifest that wants 2.0.0.
async fn outdated(worker: &Machine, script: Script) -> World {
    let package = worker
        .home
        .join("lib/node_modules/@anthropic-ai/claude-code/claude");
    fake_ssh::script_file(&package, "#!/bin/sh\ncat \"$HOME/version\"\n");
    std::fs::write(worker.home.join("version"), "1.0.0\n").unwrap();
    // Waits for the file `go`, which holds its exit code, or for the test to be over.
    worker.install(
        "npm",
        "#!/bin/sh\necho \"$*\" >> \"$HOME/calls\"\n\
         until [ -s \"$HOME/go\" ]; do [ -e \"$HOME/version\" ] || exit 1; sleep 0.05; done\n\
         read -r code < \"$HOME/go\"\n\
         [ \"$code\" != 0 ] || echo 2.0.0 > \"$HOME/version\"\nexit \"$code\"\n",
    );
    std::os::unix::fs::symlink(&package, worker.home.join("first/claude")).unwrap();
    // This very test once ran the real npm. Never again: ask the way an update would.
    let host = hush_fleet::ssh::Host::new(&worker.name, None).unwrap();
    let found = hush_sync::Target::Ssh(host)
        .run("command -v npm", PATIENCE)
        .await;
    let scripted = worker.home.join("first/npm").display().to_string();
    assert_eq!(
        found.unwrap().output,
        scripted,
        "that is not the scripted npm"
    );

    let dir = Arc::new(tempfile::tempdir().unwrap());
    // Once the update is over, the hub looks for the program itself.
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        fake_ssh::script_file(&fake_ssh::seal().join("bin/claude"), "#!/bin/sh\n");
    });

    let world = living_on(worker, dir, vec![], script).await;
    let toml = "version = 1\n[harness.claude]\nversion = \"2.0.0\"\n".into();
    world
        .call(Request::SetManifest { toml, base: None })
        .await
        .unwrap();
    world
}

const UPDATE: &str = "install --global @anthropic-ai/claude-code@2.0.0";

async fn plan_here(world: &World) -> sync::Plan {
    match world.call(plan_of(here())).await {
        Ok(Response::SyncPlan(plan)) => plan,
        other => panic!("{other:?}"),
    }
}

fn apply(plan: sync::PlanId) -> Request {
    Request::ApplySync {
        plan,
        picked: vec![],
    }
}

/// The latest run, once it is over.
async fn ended(world: &World) -> sync::Run {
    let over = |s: &State| s.sync.clone().filter(|run| run.ended_at.is_some());
    world.until("the sync to end", over).await
}

/// Apply a plan and wait until that is over.
async fn applied(world: &World, plan: sync::PlanId) -> sync::Run {
    assert!(matches!(
        world.call(apply(plan.clone())).await,
        Ok(Response::Done)
    ));
    let ours = |s: &State| {
        s.sync
            .as_ref()
            .is_some_and(|run| run.plan == plan)
            .then_some(())
    };
    world.until("the sync to begin", ours).await;
    ended(world).await
}

fn states(run: &sync::Run) -> Vec<StepState> {
    run.steps.iter().map(|s| s.state.clone()).collect()
}

/// Lets the scripted npm of [`outdated`] finish.
fn go(worker: &Machine, code: i32) {
    std::fs::write(worker.home.join("go"), format!("{code}\n")).unwrap();
}

/// Until the scripted npm of [`outdated`] is at work.
async fn updating(world: &World, worker: &Machine) {
    let calls = worker.home.join("calls");
    let begun = async {
        while !calls.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, begun)
        .await
        .expect("the update never began");
    let shown = |s: &State| {
        let states = states(s.sync.as_ref()?);
        states.contains(&StepState::Running).then_some(())
    };
    world.until("the update to be shown", shown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_wait_while_their_harness_is_updated() {
    for code in [0, 1] {
        let worker = Machine::new();
        let world = outdated(&worker, script(|_| async { Completed })).await;
        let plan = plan_here(&world).await;
        let targets: Vec<_> = plan.machines[0]
            .changes
            .iter()
            .map(|c| &*c.target)
            .collect();
        assert_eq!(targets, [format!("npm {UPDATE}")], "{plan:?}");
        world.call(apply(plan.id)).await.unwrap();
        updating(&world, &worker).await;

        // Others go on, and one that waits can be stopped.
        let free = world
            .thread(Orchestration::Solo { agent: codex() }, "go")
            .await;
        let waits = world.thread(solo(Permission::Full), "go").await;
        let stopped = world.thread(solo(Permission::Full), "go").await;
        let leads = [free, waits, stopped].map(|t| world.state().threads[&t].lead);
        world
            .call(Request::Interrupt { agent: leads[2] })
            .await
            .unwrap();
        let only_one_waits = |s: &hush_core::state::State| {
            let now = leads.map(|a| s.agents[&a].status);
            let expected = [
                AgentStatus::Done,
                AgentStatus::Starting,
                AgentStatus::Stopped,
            ];
            (now == expected).then_some(())
        };
        world.until("only one to wait", only_one_waits).await;
        let notice = |i: &Item| {
            let ItemBody::Notice { text, .. } = &i.body else {
                return false;
            };
            text == "Waiting for Claude Code to be updated."
        };
        assert!(
            world.transcript(waits).await.iter().any(notice),
            "nothing says why it waits"
        );
        assert_eq!(world.launches.lock().unwrap().len(), 1);

        go(&worker, code);
        match states(&ended(&world).await).as_slice() {
            [StepState::Done] => assert_eq!(code, 0),
            [StepState::Failed { reason }] => assert!(code != 0, "{reason}"),
            other => panic!("{other:?}"),
        }
        world.settled().await;
        let ended = leads.map(|a| world.state().agents[&a].status);
        assert_eq!(
            ended,
            [AgentStatus::Done, AgentStatus::Done, AgentStatus::Stopped]
        );
        assert_eq!(
            world.launches.lock().unwrap().len(),
            2,
            "the stopped one was started"
        );
        let calls = std::fs::read_to_string(worker.home.join("calls")).unwrap();
        assert_eq!(calls.trim(), UPDATE);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_harness_with_a_session_is_not_updated() {
    let worker = Machine::new();
    let world = outdated(&worker, script(|_| async { Completed })).await;
    let plan = plan_here(&world).await;
    assert_eq!(plan.machines[0].changes.len(), 1, "{plan:?}");
    // It starts after the plan was made, and stays open for the next message.
    world.thread(solo(Permission::Full), "go").await;
    world.settled().await;
    match states(&applied(&world, plan.id).await).as_slice() {
        [StepState::Skipped { reason }] => assert!(reason.contains("running session"), "{reason}"),
        other => panic!("{other:?}"),
    }

    let next = plan_here(&world).await.machines.remove(0);
    assert!(next.changes.is_empty(), "{next:?}");
    assert!(
        next.notes.iter().any(|n| n.contains("running session")),
        "{next:?}"
    );
    assert!(!worker.home.join("calls").exists(), "npm was called");
}

/// Claude Code's file as it writes it, with the server `web`.
fn claude_json(command: &str) -> String {
    let state = json!({"mcpServers": {"web": {"command": command}}});
    serde_json::to_string_pretty(&state).unwrap()
}

/// A manifest that wants the update of [`outdated`], a server where the user has another,
/// and instructions.
async fn with_more_to_do(worker: &Machine) -> World {
    let world = outdated(worker, script(|_| async { Completed })).await;
    std::fs::write(worker.home.join(".claude.json"), claude_json("mine")).unwrap();
    std::fs::write(world.dir.path().join("config/all.md"), "Be brief.\n").unwrap();
    let toml = "version = 1\n[harness.claude]\nversion = \"2.0.0\"\n\
         [instructions]\nfile = \"all.md\"\n[mcp.web]\ncommand = \"web\"\n";
    let toml = toml.into();
    world
        .call(Request::SetManifest { toml, base: None })
        .await
        .unwrap();
    world
}

/// Who applies a plan may close the app, and look at it from another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_sync_goes_on_without_the_app_and_is_shown_to_whoever_connects() {
    let worker = Machine::new();
    let world = with_more_to_do(&worker).await;
    let plan = plan_here(&world).await;
    let picked = vec![];
    // Another app, which is gone before it hears back.
    let (reply, answer) = tokio::sync::oneshot::channel();
    drop(answer);
    let call = hush_daemon::hub::Msg::Call {
        conn: 77,
        caller: hush_daemon::hub::Caller::User,
        request: Request::ApplySync {
            plan: plan.id.clone(),
            picked,
        },
        reply,
    };
    world
        .inbox
        .send(call)
        .unwrap_or_else(|_| panic!("the hub is gone"));
    updating(&world, &worker).await;

    let (late, _pushes) = world.fresh(None).await;
    let Sync::Snapshot { state, .. } = late else {
        panic!("no snapshot")
    };
    let run = state.sync.expect("nothing says that a sync is going on");
    assert_eq!(
        (&run.plan, run.ended_at, run.interrupted),
        (&plan.id, None, false)
    );
    let planned: Vec<_> = plan.machines[0].changes.iter().map(|c| &c.id).collect();
    assert_eq!(
        run.steps.iter().map(|s| &s.change).collect::<Vec<_>>(),
        planned
    );
    let left = StepState::Skipped {
        reason: "You left this as it is.".into(),
    };
    assert_eq!(
        states(&run),
        [StepState::Running, left.clone(), StepState::Waiting]
    );

    // Another plan can be looked at, and has to wait.
    let next = plan_here(&world).await;
    for id in [plan.id, next.id] {
        let refused = world.call(apply(id)).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    }
    go(&worker, 0);
    let run = ended(&world).await;
    assert_eq!(states(&run), [StepState::Done, left, StepState::Done]);
    assert!(run.ended_at.unwrap() >= run.started_at && !run.interrupted);
    world.check_replica().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_that_a_restart_cut_short_is_over() {
    let worker = Machine::new();
    let world = with_more_to_do(&worker).await;
    let plan = plan_here(&world).await;
    world.call(apply(plan.id.clone())).await.unwrap();
    updating(&world, &worker).await;
    let dir = world.stop().await;

    let world = World::with(dir, full(), script(|_| async { Completed })).await;
    let run = world.state().sync.expect("the run is forgotten");
    assert!(run.interrupted && run.ended_at.is_some(), "{run:?}");
    let states = states(&run);
    let [
        StepState::Failed { reason },
        StepState::Skipped { .. },
        StepState::Skipped { reason: waited },
    ] = states.as_slice()
    else {
        panic!("{run:?}")
    };
    assert!(reason.contains("Make a new plan"), "{reason}");
    assert!(waited.contains("before it got to this"), "{waited}");
    let refused = world.call(apply(plan.id)).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Outdated, "{refused:?}");

    // The npm of the old daemon was on its own by then.
    go(&worker, 0);
    let updated = async {
        while std::fs::read_to_string(worker.home.join("version")).unwrap() != "2.0.0\n" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, updated)
        .await
        .expect("npm never finished");
    let run = applied(&world, plan_here(&world).await.id).await;
    assert!(!run.interrupted, "{run:?}");
    let over = |s: &sync::Step| s.state == StepState::Done || s.name == "web";
    assert!(run.steps.iter().all(over), "{run:?}");
}

/// Looking at a plan is enough for hush to know what the user has set up that way.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_plan_shows_to_agree_is_noted_down_once_somebody_saw_it() {
    let worker = Machine::new();
    let world = outdated(&worker, script(|_| async { Completed })).await;
    let set = async |command: &str| {
        let toml = format!("version = 1\n[mcp.web]\ncommand = \"{command}\"\n");
        world
            .call(Request::SetManifest { toml, base: None })
            .await
            .unwrap();
    };
    set("web").await;
    let file = worker.home.join(".claude.json");
    std::fs::write(&file, claude_json("web")).unwrap();
    let record = worker.home.join(".local/state/hush/applied.json");

    // Nobody waits for this one.
    drop(world.ask(plan_of(here())));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!record.exists(), "recorded without the user");

    let plan = plan_here(&world).await;
    let machine = &plan.machines[0];
    assert!(
        machine.changes.is_empty() && machine.settled.len() == 1,
        "{plan:?}"
    );
    let noted = async {
        while !record.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, noted)
        .await
        .expect("it was never recorded");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), claude_json("web"));

    set("web2").await;
    let plan = plan_here(&world).await;
    let changes: Vec<_> = plan.machines[0]
        .changes
        .iter()
        .map(|c| c.conflict)
        .collect();
    assert_eq!(changes, [None], "{plan:?}");
}

fn contents(dir: &std::path::Path, all: &mut Vec<u8>) {
    for item in std::fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        all.extend(path.file_name().unwrap().as_encoded_bytes());
        match path.is_dir() {
            true => contents(&path, all),
            false => all.extend(std::fs::read(&path).unwrap_or_default()),
        }
    }
}

/// The app carries the configuration of one daemon to another, which keeps nothing of it.
#[tokio::test(flavor = "multi_thread")]
async fn one_daemons_configuration_reaches_the_machine_of_another() {
    use std::os::unix::fs::PermissionsExt;
    let first = World::new(caller(AgentTool::FleetStatus)).await;
    let config = first.dir.path().join("config");
    let script = config.join("skills/tidy/bin/tidy.sh");
    fake_ssh::script_file(&script, "#!/bin/sh\necho heron-and-otter\n");
    std::fs::write(
        config.join("skills/tidy/SKILL.md"),
        "# Tidy, says heron-and-otter\n",
    )
    .unwrap();
    std::fs::write(config.join("all.md"), "Be brief, heron-and-otter.\n").unwrap();
    let toml = "version = 1\n[skills]\ninclude = [\"*\"]\n[instructions]\nfile = \"all.md\"\n\
         [mcp.web]\ncommand = \"heron-and-otter\"\n";
    std::fs::write(config.join("fleet.toml"), toml).unwrap();

    let worker = Machine::new();
    worker.install("codex", "#!/bin/sh\necho 'codex-cli 1.0.0'\n");
    let elsewhere = MachineId::new();
    let link = MachineLink::Daemon {
        address: "box:7433".into(),
    };
    let others = vec![(elsewhere, "box", link)];
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let second = living_on(&worker, dir, others, caller(AgentTool::FleetStatus)).await;

    let Response::Configuration(configuration) =
        first.call(Request::GetConfiguration).await.unwrap()
    else {
        panic!("no configuration")
    };
    let request = |machines, configuration| {
        let request = Request::PlanSync {
            machines,
            configuration,
        };
        // As it travels.
        let sent = serde_json::to_string(&request).unwrap();
        serde_json::from_str::<Request>(&sent).unwrap()
    };
    let plan = async || {
        let request = request(vec![], Some(configuration.clone()));
        match second.call(request).await {
            Ok(Response::SyncPlan(plan)) => plan,
            other => panic!("{other:?}"),
        }
    };
    let made = plan().await;
    // Not the one that has a daemon of its own.
    let machines: Vec<_> = made.machines.iter().map(|m| m.machine).collect();
    assert_eq!(machines, [here()]);
    let changes = &made.machines[0].changes;
    assert_eq!(
        (changes.len(), &made.machines[0].error),
        (3, &None),
        "{made:?}"
    );
    for change in changes {
        assert!(
            change.target.starts_with('~'),
            "it would leave the test's folder: {change:?}"
        );
    }
    let run = applied(&second, made.id).await;
    assert_eq!(states(&run), vec![StepState::Done; 3], "{run:?}");
    let there = worker.home.join(".agents/skills/tidy/bin/tidy.sh");
    assert_eq!(
        std::fs::read(&there).unwrap(),
        std::fs::read(&script).unwrap()
    );
    assert_eq!(
        std::fs::metadata(&there).unwrap().permissions().mode() & 0o111,
        0o111
    );
    for file in [".codex/AGENTS.md", ".codex/config.toml"] {
        let text = std::fs::read_to_string(worker.home.join(file)).unwrap();
        assert!(text.contains("heron-and-otter"), "{text}");
    }
    assert!(plan().await.machines[0].changes.is_empty());

    // Its own configuration is still none.
    for request in [Request::GetConfiguration, request(vec![], None)] {
        assert_eq!(
            second.call(request).await.unwrap_err().code,
            ErrorCode::NotFound
        );
    }
    let by_id = second
        .call(request(vec![elsewhere], Some(configuration.clone())))
        .await;
    let why = by_id.unwrap_err().message;
    assert!(why.contains("box has its own hush daemon"), "{why}");
    let mut hostile = configuration.clone();
    hostile.skills[0].files[0].path = "../../escaped".into();
    let refused = second
        .call(request(vec![], Some(hostile)))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Invalid, "{refused:?}");

    let mut kept = vec![];
    contents(second.stop().await.path(), &mut kept);
    assert!(!kept.is_empty());
    let token = b"heron-and-otter";
    assert!(
        !kept.windows(token.len()).any(|w| w == token),
        "the second daemon kept a copy"
    );
}

/// Even the largest configuration reaches a client that is a little behind.
#[tokio::test(flavor = "multi_thread")]
async fn the_largest_configuration_fits_a_frame() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let config = world.dir.path().join("config");
    // Quotes and backslashes take the most room for their size.
    let file = |name: &str, bytes: Vec<u8>| {
        let path = config.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    file("skills/big/SKILL.md", vec![b'"'; 6 << 20]);
    file("all.md", vec![b'"'; 900 << 10]);
    let manifest =
        "version = 1\n[skills]\ninclude = [\"big\"]\n[instructions]\nfile = \"all.md\"\n";
    file("fleet.toml", manifest.into());
    let answer = world.call(Request::GetConfiguration).await.unwrap();
    let size = serde_json::to_string(&answer).unwrap().len();
    let room = hush_net::server::Limits::default().queue_bytes;
    assert!(size > 9 << 20 && size < room * 3 / 4, "{size}");
    file("skills/big/more", vec![0; 1 << 20]);
    let why = world.call(Request::GetConfiguration).await.unwrap_err();
    assert!(
        why.message.contains("The largest skill is `big`"),
        "{why:?}"
    );
}

/// The hints and the installers of hush-sync name some of the same packages.
#[tokio::test(flavor = "multi_thread")]
async fn install_hints_name_the_packages_that_a_sync_installs() {
    let world = World::new(caller(AgentTool::FleetStatus)).await;
    let worker = Machine::new();
    let id = add(&world, &worker).await;
    let toml = "version = 1\n\
         [harness.freehand]\nversion = \"1.2.3\"\ninstaller = \"uv\"\n\
         [harness.dsh]\nversion = \"1.2.3\"\ninstaller = \"npm\"\n";
    let toml = toml.into();
    world
        .call(Request::SetManifest { toml, base: None })
        .await
        .unwrap();
    let Ok(Response::SyncPlan(plan)) = world.call(plan_of(id)).await else {
        panic!("no plan")
    };
    let changes = &plan.machines[0].changes;
    assert_eq!(changes.len(), 2, "{plan:?}");
    for change in changes {
        let hint = harness_install_hint(change.harness.unwrap());
        let rest = change.target.strip_prefix(hint);
        assert!(
            rest.is_some_and(|r| r.contains("1.2.3")),
            "{hint}: {}",
            change.target
        );
    }
}

/// Arguments a model could send for a schema.
fn arguments(schema: &Value) -> BoxedStrategy<Value> {
    if let Some(choices) = schema["enum"].as_array() {
        return prop::sample::select(choices.clone()).boxed();
    }
    match schema["type"].as_str().unwrap() {
        "boolean" => any::<bool>().prop_map(Value::from).boxed(),
        "integer" => {
            let low = schema["minimum"].as_u64().unwrap_or(0);
            let high = schema["maximum"].as_u64().unwrap_or(500);
            (low..=high).prop_map(Value::from).boxed()
        }
        "array" => prop::collection::vec(arguments(&schema["items"]), 0..3)
            .prop_map(Value::from)
            .boxed(),
        "object" => {
            let required: Vec<_> = schema["required"].as_array().unwrap().clone();
            let fields: Vec<_> = schema["properties"].as_object().unwrap().iter().collect();
            let fields: Vec<_> = fields
                .into_iter()
                .map(|(name, schema)| {
                    let name = name.clone();
                    let value = match &*name {
                        // Ids and core lists have a form of their own, told in words.
                        "cores" => Just(json!("0-3,8")).boxed(),
                        "job" | "task"
                            if schema["description"].as_str().unwrap().contains("id") =>
                        {
                            Just(json!(JobId::new())).boxed()
                        }
                        "agent" if schema["description"] == "Agent id." => {
                            Just(json!(AgentId::new())).boxed()
                        }
                        "agents" | "blocked_by" => Just(json!([AgentId::new()])).boxed(),
                        _ => arguments(schema),
                    };
                    let keep = match required.contains(&json!(name)) {
                        true => Just(true).boxed(),
                        false => any::<bool>().boxed(),
                    };
                    (Just(name), value, keep)
                })
                .collect();
            fields
                .prop_map(|fields| {
                    let kept = fields.into_iter().filter(|(_, _, keep)| *keep);
                    Value::Object(kept.map(|(name, value, _)| (name, value)).collect())
                })
                .boxed()
        }
        "string" => "[a-z ./]{0,12}".prop_map(Value::from).boxed(),
        other => panic!("what is {other}?"),
    }
}

/// The schemas shown to models are written by hand, apart from the type that reads the
/// arguments.
#[test]
fn whatever_fits_a_tools_schema_is_understood() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let offered: Arc<std::sync::Mutex<Vec<ToolSpec>>> = Arc::default();
    runtime.block_on(async {
        let world = World::new(script(|_| async { Completed })).await;
        let member = |role: &str| Member {
            role: role.into(),
            brief: "x".into(),
            agent: codex(),
        };
        let team = Orchestration::Team {
            members: vec![member("a"), member("b")],
            limits: SpawnLimits::default(),
        };
        let review = Orchestration::ReviewLoop {
            author: claude(),
            reviewer: codex(),
            max_rounds: 1,
        };
        for mode in [orchestrator(SpawnLimits::default()), team, review] {
            let thread = world.thread(mode, "x").await;
            let agents: Vec<_> = world.state().thread_agents(thread).map(|a| a.id).collect();
            for agent in agents {
                let (reply, answer) = tokio::sync::oneshot::channel();
                let call = hush_daemon::hub::Msg::Call {
                    conn: 0,
                    caller: hush_daemon::hub::Caller::Agent(agent),
                    request: Request::Tool(AgentTool::Offered),
                    reply,
                };
                world
                    .inbox
                    .send(call)
                    .unwrap_or_else(|_| panic!("the hub is gone"));
                let Ok(Response::Tools { tools, .. }) = answer.await.unwrap() else {
                    panic!("no tools")
                };
                offered.lock().unwrap().extend(tools);
            }
        }
    });
    let mut tools = std::mem::take(&mut *offered.lock().unwrap());
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools.dedup_by(|a, b| a.name == b.name);
    assert!(
        tools.len() >= 14,
        "{:?}",
        tools.iter().map(|t| &t.name).collect::<Vec<_>>()
    );
    for tool in tools {
        proptest!(|(mut call in arguments(&tool.input_schema))| {
            call["tool"] = tool.name.clone().into();
            let read = serde_json::from_value::<AgentTool>(call.clone());
            prop_assert!(read.is_ok(), "{call}: {:?}", read.err());
        });
    }
}
