//! Labelling, binding and ending process trees on Linux. With a systemd user session the
//! scopes are systemd's, in a container they are marks in the environment; both must do.
#![cfg(target_os = "linux")]

use hush_core::{
    fleet::CoreSet,
    ids::{AgentId, JobId},
};
use hush_fleet::{
    cores::{Hold, Scope, Scopes},
    job::{JobEvent, JobSpec, Target, start},
};
use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};

fn spawn(wrapper: Vec<String>, script: &str) -> Child {
    let argv = [&wrapper[..], &["sh".into(), "-c".into(), script.into()]].concat();
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]).stdout(Stdio::piped());
    command.spawn().unwrap()
}

fn line(child: &mut Child) -> String {
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    line.trim().into()
}

fn allowed(pid: &str) -> Option<CoreSet> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let mut lines = status.lines();
    if lines.clone().any(|l| l.starts_with("State:\tZ")) {
        return None;
    }
    let list = lines.find_map(|l| l.strip_prefix("Cpus_allowed_list:"));
    Some(list.unwrap().parse().unwrap())
}

#[tokio::test]
async fn a_tree_starts_on_its_cores_moves_while_forking_and_ends_whole() {
    let scopes = Scopes::detect().await;
    let cores = allowed("thread-self").unwrap();
    let one = CoreSet::from_iter([cores.iter().next().unwrap()]);
    let other = if cores.len() == 1 {
        one.clone()
    } else {
        CoreSet::from_iter(cores.iter().skip(1).take(2))
    };
    let scope = Scope::agent(AgentId::new());

    // One child leaves the session and ignores TERM, and one forks all the time.
    let script = "setsid sh -c 'trap \"\" TERM; while :; do sleep 60; done' &
        away=$!; (while :; do sleep 0.01; done) & echo $$ $away '${HOME}'; wait";
    let mut child = spawn(scopes.wrapper(&scope, Some(&one)), script);
    let printed = line(&mut child);
    let pids: Vec<&str> = printed.split(' ').take(2).collect();
    assert_eq!(pids[0], child.id().to_string(), "the pid is kept");
    assert!(
        printed.ends_with(" ${HOME}"),
        "arguments are kept: {printed}"
    );
    for pid in &pids {
        assert_eq!(allowed(pid).unwrap(), one);
    }

    for cores in [&other, &one, &other] {
        let hold = scopes.pin(&scope, Some(cores)).await.unwrap();
        assert_eq!(hold, Hold::Bound(cores.clone()));
        // Whoever was forked since then has the new cores too.
        assert_eq!(scopes.pin(&scope, Some(cores)).await.unwrap(), hold);
        for pid in &pids {
            assert_eq!(allowed(pid).unwrap(), *cores);
        }
    }
    // Unpinning may also release a narrower affinity inherited from the test runner.
    let Hold::Bound(all) = scopes.pin(&scope, None).await.unwrap() else {
        panic!("the scope was not bound")
    };
    assert!(cores.iter().all(|core| all.contains(core)));
    for pid in &pids {
        assert_eq!(allowed(pid).unwrap(), all);
    }

    // Cores that do not exist are refused, and change nothing.
    let nowhere = CoreSet::from_iter([all.iter().max().unwrap() + 1]);
    assert!(scopes.pin(&scope, Some(&nowhere)).await.is_err());
    for pid in &pids {
        assert_eq!(allowed(pid).unwrap(), all);
    }

    scopes.kill(&scope).await.unwrap();
    assert_eq!(
        allowed(pids[1]),
        None,
        "the child in its own session survived"
    );
    child.wait().unwrap();
    assert!(scopes.pin(&scope, None).await.is_err(), "nothing is left");
}

#[tokio::test]
async fn a_tree_without_a_claim_is_still_labelled() {
    let scopes = Scopes::detect().await;
    let scope = Scope::agent(AgentId::new());
    let mut child = spawn(scopes.wrapper(&scope, None), "echo up; sleep 60; exit 4");
    line(&mut child);
    let other = Scope::agent(AgentId::new());
    scopes.kill(&other).await.unwrap();
    assert!(child.try_wait().unwrap().is_none(), "another agent's kill");
    scopes.kill(&scope).await.unwrap();
    assert!(child.wait().unwrap().code().is_none(), "ended by a signal");
}

#[tokio::test]
async fn a_cancelled_job_ends_a_child_in_its_own_session() {
    let usable = allowed("thread-self").unwrap();
    let cores = CoreSet::from_iter([usable.iter().last().unwrap()]);
    let script = "setsid sh -c 'trap \"\" TERM; echo $$; while :; do sleep 60; done' & wait";
    let spec = JobSpec {
        id: JobId::new(),
        cwd: std::env::temp_dir(),
        argv: ["sh", "-c", script].map(Into::into).into(),
        cores: Some(cores.clone()),
        fetch: vec![],
        env: vec![],
        include: vec![],
    };
    let (handle, mut events) = start(Target::Local, spec);
    let pid = loop {
        match events.recv().await.expect("the job runs") {
            JobEvent::Output(text) => break text.trim().to_string(),
            other => println!("{other:?}"),
        }
    };
    assert_eq!(allowed(&pid).unwrap(), cores);
    handle.cancel();
    while tokio::time::timeout(Duration::from_secs(60), events.recv())
        .await
        .expect("it ends")
        .is_some()
    {}
    assert_eq!(allowed(&pid), None);
}
