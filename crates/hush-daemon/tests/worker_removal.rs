//! A job can start between the client's confirmation and the hub's next call.

mod support;

use hush_core::{
    fleet::{JobState, MachineLink},
    ids::JobId,
};
use hush_protocol::{ErrorCode, Request, Response, RunJob, WorkerRemoval};
use support::{World, fake_ssh, here, repository, script};

#[tokio::test(flavor = "multi_thread")]
async fn only_the_confirmed_ssh_link_and_jobs_can_be_removed() {
    let worker = fake_ssh::Machine::new();
    let world = World::new(script(|_| async { unreachable!() })).await;
    let add = Request::AddMachine {
        name: None,
        link: MachineLink::Ssh {
            destination: worker.name.clone(),
            port: None,
        },
        accepts_jobs: true,
    };
    let Response::Machine { machine } = world.call(add).await.unwrap() else {
        panic!("no worker")
    };
    let idle = world
        .until("the worker", |state| {
            WorkerRemoval::capture(here(), machine, state)
        })
        .await;
    let run = Request::RunJob(RunJob {
        machine,
        agent: None,
        cwd: repository(world.dir.path()).display().to_string(),
        argv: vec!["sleep".into(), "30".into()],
        cores: None,
        fetch: vec![],
    });
    let Response::Job { job } = world.call(run).await.unwrap() else {
        panic!("no job")
    };
    let busy = world
        .until("the job to start", |state| {
            (state.jobs.get(&job.id)?.state == JobState::Running).then(|| WorkerRemoval {
                jobs: [job.id].into(),
                ..idle.clone()
            })
        })
        .await;
    for stale in [
        idle,
        WorkerRemoval {
            owner: machine,
            ..busy.clone()
        },
        WorkerRemoval {
            port: Some(2222),
            ..busy.clone()
        },
        WorkerRemoval {
            jobs: [JobId::new()].into(),
            ..busy.clone()
        },
    ] {
        let failure = world.call(Request::RemoveWorker(stale)).await.unwrap_err();
        assert_eq!(failure.code, ErrorCode::Outdated);
    }
    assert!(world.state().machines.contains_key(&machine));
    assert_eq!(world.state().jobs[&job.id].state, JobState::Running);
    world.call(Request::RemoveWorker(busy)).await.unwrap();
    world
        .until("removal and cancellation", |state| {
            (!state.machines.contains_key(&machine)
                && state.jobs.get(&job.id)?.state == JobState::Cancelled)
                .then_some(())
        })
        .await;
    world.check_replica().await;
}
