//! `scripts/test-live --confirm hush-fleet::real_machine::jobs_on_a_real_machine`
//! runs with `HUSH_TEST_SSH=<ssh destination>` set to a Linux
//! machine with systemd, on which it makes one project copy in `~/.cache/hush/work` and
//! ends everything it starts.

use hush_core::{
    fleet::{CoreSet, JobState},
    ids::JobId,
};
use hush_fleet::{
    job::{JobEvent, JobSpec, Target, preflight, start},
    ssh::Host,
};
use std::{
    process::Command,
    time::{Duration, Instant},
};
use tokio::sync::mpsc::Receiver;

async fn output(events: &mut Receiver<JobEvent>) -> String {
    loop {
        match events.recv().await.expect("output comes first") {
            JobEvent::Output(text) => return text,
            JobEvent::State(JobState::Failed { reason }) => panic!("{reason}"),
            other => println!("{other:?}"),
        }
    }
}

async fn last(mut events: Receiver<JobEvent>) -> JobState {
    let mut last = None;
    while let Some(event) = events.recv().await {
        println!("{event:?}");
        if let JobEvent::State(state) = event {
            last = Some(state);
        }
    }
    last.unwrap()
}

/// Our own child that runs the job's session.
fn ssh_client() -> String {
    let ps = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,command="])
        .output();
    let ps = String::from_utf8(ps.unwrap().stdout).unwrap();
    let me = std::process::id().to_string();
    let mut children = ps.lines().filter_map(|l| {
        let mut words = l.split_whitespace();
        let (pid, parent) = (words.next()?, words.next()?);
        (parent == me && l.contains("ControlMaster=auto")).then_some(pid)
    });
    children.next().expect("an ssh client").into()
}

#[tokio::test]
#[ignore = "needs explicit approval and a real SSH machine via scripts/test-live"]
async fn jobs_on_a_real_machine() {
    assert!(std::env::var("HUSH_LIVE_TEST").as_deref() == Ok("jobs_on_a_real_machine"));
    let destination = std::env::var("HUSH_TEST_SSH").expect("HUSH_TEST_SSH names a host");
    let host = Host::new(&destination, None).unwrap();
    let target = Target::Ssh(host.clone());
    let look = preflight(&target).await.unwrap();
    println!("{look:#?}");

    let repo = tempfile::tempdir().unwrap();
    let git = Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args(["init", "-q"])
        .status();
    assert!(git.unwrap().success());
    std::fs::write(repo.path().join("input"), "from here\n").unwrap();
    let job = |script: &str| JobSpec {
        id: JobId::new(),
        cwd: repo.path().into(),
        argv: ["sh", "-c", script].map(Into::into).into(),
        cores: Some(CoreSet::from_iter([1, 2])),
        fetch: vec![],
        env: vec![],
        include: vec![],
    };

    let mut build = job("cat input > made; nproc; exit 255");
    build.fetch = vec!["made".into()];
    let started = Instant::now();
    let (_handle, mut events) = start(target.clone(), build);
    assert_eq!(output(&mut events).await, "2\n");
    assert_eq!(last(events).await, JobState::Exited { code: 255 });
    println!("a small job took {:?}", started.elapsed());
    assert_eq!(
        std::fs::read(repo.path().join("made")).unwrap(),
        b"from here\n"
    );

    let alive = async |pid: &str| {
        let script = format!("[ -d /proc/{pid} ]");
        let out = host.run(&script, b"", Duration::from_secs(30)).await;
        out.unwrap().code == 0
    };
    let script = "setsid sh -c 'trap \"\" TERM; echo $$; while :; do sleep 60; done' & wait";

    let (handle, mut events) = start(target.clone(), job(script));
    let pid = output(&mut events).await;
    assert!(alive(pid.trim()).await);
    handle.cancel();
    assert_eq!(last(events).await, JobState::Cancelled);
    assert!(!alive(pid.trim()).await, "survived a cancel");

    let (_handle, mut events) = start(target, job(script));
    let pid = output(&mut events).await;
    let killed = Command::new("kill").args(["-9", &ssh_client()]).status();
    assert!(killed.unwrap().success());
    let JobState::Failed { reason } = last(events).await else {
        panic!("the connection is gone")
    };
    assert!(reason.starts_with("lost the connection"), "{reason}");
    let since = Instant::now();
    while alive(pid.trim()).await {
        assert!(since.elapsed() < Duration::from_secs(20), "survived ssh");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("the tree ended {:?} after ssh", since.elapsed());
}
