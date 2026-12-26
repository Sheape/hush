//! Build tools really keep to the pool, also when it changes under them.

#[path = "support/fake_ssh.rs"]
#[allow(unused_imports)]
mod fake_ssh;

use hush_core::ids::AgentId;
use hush_fleet::cores::{Jobserver, Scope, build_env, make_reads_fifo};
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tokio::process::{Child, Command};

/// A cargo project of `count` independent packages whose build scripts each hold a slot
/// for a while and record when.
fn project(dir: &Path, count: usize) {
    fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nmembers = [\"p*\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    let build = r#"use std::{fs::OpenOptions, io::Write, time::*};
        fn main() {
            let mut log = OpenOptions::new().append(true).create(true)
                .open(std::env::var("LOG").unwrap()).unwrap();
            let mut say = |what: i8| {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
                log.write_all(format!("{} {what}\n", now.as_micros()).as_bytes()).unwrap();
            };
            say(1);
            std::thread::sleep(Duration::from_millis(1000));
            say(-1);
        }"#;
    for i in 0..count {
        let package = dir.join(format!("p{i}"));
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(package.join("src/lib.rs"), "").unwrap();
        fs::write(package.join("build.rs"), build).unwrap();
        let manifest = format!("[package]\nname = \"p{i}\"\nedition = \"2024\"\n");
        fs::write(package.join("Cargo.toml"), manifest).unwrap();
    }
}

fn cargo(dir: &Path, log: &Path, env: &[(String, String)]) -> Command {
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args(["build", "--offline", "--quiet"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env("LOG", log)
        // Cargo hands its own jobserver to these tests.
        .env_remove("CARGO_MAKEFLAGS")
        .env_remove("MAKEFLAGS")
        .env_remove("MFLAGS")
        .envs(env.iter().map(|(k, v)| (k, v)))
        .kill_on_drop(true);
    cargo
}

/// (time in µs, running after it) for every start and end.
fn running(log: &Path) -> Vec<(u64, i32)> {
    let text = fs::read_to_string(log).unwrap_or_default();
    let mut events: Vec<(u64, i32)> = text
        .lines()
        .map(|l| l.split_once(' ').unwrap())
        .map(|(at, what)| (at.parse().unwrap(), what.parse().unwrap()))
        .collect();
    events.sort();
    let mut now = 0;
    for (_, what) in &mut events {
        now += *what;
        *what = now;
    }
    events
}

fn peak(events: &[(u64, i32)]) -> i32 {
    events.iter().map(|e| e.1).max().unwrap_or(0)
}

async fn wait_for(builds: &mut [Child], what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while !ready() {
        for build in &mut *builds {
            if let Some(status) = build.try_wait().unwrap() {
                panic!("Cargo exited with {status} while waiting for {what}");
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn cargo_builds_share_a_pool_and_follow_its_size() {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let logs = tempfile::tempdir().unwrap();
    let log = logs.path().join("log");
    dirs.iter().for_each(|d| project(d.path(), 16));
    let mut server = Jobserver::new(&Scope::agent(AgentId::new()), 3).unwrap();

    // A larger number that cargo must not follow while there is a pool.
    let mut env = build_env(3, Some(&server));
    env.push(("CARGO_BUILD_JOBS".into(), "8".into()));
    let mut builds = dirs
        .each_ref()
        .map(|d| cargo(d.path(), &log, &env).spawn().unwrap());
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);

    wait_for(&mut builds, "14 build script events", || {
        running(&log).len() >= 14
    })
    .await;
    server.resize(7).unwrap();
    let grown = now().unwrap().as_micros() as u64;
    for build in &mut builds {
        assert!(build.wait().await.unwrap().success());
    }
    // Two builds, each with a slot of its own besides the pool's 2, then 6.
    let (before, after): (Vec<_>, Vec<_>) = running(&log).iter().partition(|e| e.0 < grown);
    let (small, large) = (peak(&before), peak(&after));
    assert!((3..=4).contains(&small), "{small} at once with 3 slots");
    assert!((5..=8).contains(&large), "{large} at once with 7 slots");

    // The environment still says 3 and 8.
    server.resize(2).unwrap();
    let log = logs.path().join("shrunk");
    let again = tempfile::tempdir().unwrap();
    project(again.path(), 6);
    let done = cargo(again.path(), &log, &env).status().await.unwrap();
    assert!(done.success());
    assert_eq!(peak(&running(&log)), 2);
}

#[tokio::test]
async fn slots_of_killed_builds_can_be_put_back() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path(), 6);
    let mut server = Jobserver::new(&Scope::agent(AgentId::new()), 3).unwrap();
    let env = build_env(3, Some(&server));
    let log = dir.path().join("killed");
    let mut build = cargo(dir.path(), &log, &env).spawn().unwrap();
    wait_for(std::slice::from_mut(&mut build), "three busy slots", || {
        peak(&running(&log)) >= 3
    })
    .await;
    build.kill().await.unwrap();
    // The build scripts it had started end by themselves.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    server.refill().unwrap();

    let log = dir.path().join("after");
    let done = cargo(dir.path(), &log, &env).status().await.unwrap();
    assert!(done.success());
    assert_eq!(peak(&running(&log)), 3);
}

/// A daemon that is killed cannot clean up after itself.
#[test]
fn pools_without_an_owner_are_swept_and_others_kept() {
    let mine = Jobserver::new(&Scope::agent(AgentId::new()), 2).unwrap();
    let env = build_env(2, Some(&mine));
    let flags = &env.iter().find(|(k, _)| k == "MAKEFLAGS").unwrap().1;
    let mine_path = Path::new(flags.split_once("fifo:").unwrap().1);
    let orphan = mine_path.with_file_name(format!("{}.jobs", AgentId::new()));
    let run = |program: &str, args: &[&OsStr]| {
        let done = std::process::Command::new(program).args(args).status();
        assert!(done.unwrap().success(), "{program}");
    };
    run("mkfifo", &[orphan.as_os_str()]);
    let long_ago = ["-t", "202001010000"].map(OsStr::new);
    for path in [orphan.as_path(), mine_path] {
        run("touch", &[&long_ago[..], &[path.as_os_str()]].concat());
    }

    // Once per process, so it takes another one: this test binary, running nothing slow.
    let again = std::env::current_exe().unwrap();
    run(
        again.to_str().unwrap(),
        &["one_more_pool", "--ignored"].map(OsStr::new),
    );
    assert!(!orphan.exists() && mine_path.exists());
}

#[test]
#[ignore = "run by the test above"]
fn one_more_pool() {
    Jobserver::new(&Scope::agent(AgentId::new()), 1).unwrap();
}

/// Agents can write where the pool lies. One that puts another FIFO there must not make
/// whoever resizes the pool wait for it.
#[test]
fn a_pool_that_was_replaced_does_not_block() {
    let mut server = Jobserver::new(&Scope::agent(AgentId::new()), 3).unwrap();
    let env = build_env(3, Some(&server));
    let flags = &env.iter().find(|(k, _)| k == "MAKEFLAGS").unwrap().1;
    let path = Path::new(flags.split_once("fifo:").unwrap().1);
    fs::remove_file(path).unwrap();
    let made = std::process::Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
    let (done, resized) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(server.resize(1).is_err()));
    let refused = resized.recv_timeout(Duration::from_secs(10));
    assert!(refused.expect("it waits for a writer"));
}

#[tokio::test]
async fn an_old_make_is_recognised() {
    let dir = tempfile::tempdir().unwrap();
    let make = dir.path().join("make");
    let path: &OsStr = dir.path().as_os_str();
    assert!(make_reads_fifo(path).await, "nothing to break");
    for (version, reads) in [
        ("GNU Make 3.81\nCopyright", false),
        ("GNU Make 4.3\nBuilt for", false),
        ("GNU Make 4.4.1\nBuilt for", true),
        ("GNU Make 5.0", true),
        ("bmake", false),
    ] {
        fake_ssh::script_file(&make, &format!("#!/bin/sh\necho '{version}'\n"));
        assert_eq!(make_reads_fifo(path).await, reads, "{version}");
    }
}

/// Where the installed make is new enough, it must take the pool as we announce it.
#[tokio::test]
async fn make_draws_from_the_pool() {
    let path = std::env::var_os("PATH").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let found = Command::new("make").arg("--version").output().await;
    if found.is_err() || !make_reads_fifo(&path).await {
        println!("skipped: no make 4.4");
        return;
    }
    let targets: Vec<String> = (0..9).map(|i| format!("t{i}")).collect();
    let targets = targets.join(" ");
    let rule =
        "\t@echo \"$$(date +%s%6N) 1\" >> log; sleep 0.5; echo \"$$(date +%s%6N) -1\" >> log";
    fs::write(
        dir.path().join("Makefile"),
        format!("all: {targets}\n{targets}:\n{rule}\n"),
    )
    .unwrap();
    let server = Jobserver::new(&Scope::agent(AgentId::new()), 3).unwrap();
    let make = Command::new("make")
        .current_dir(dir.path())
        .env_remove("CARGO_MAKEFLAGS")
        .envs(build_env(3, Some(&server)))
        .output()
        .await
        .unwrap();
    assert!(make.status.success(), "{make:?}");
    assert_eq!(String::from_utf8_lossy(&make.stderr), "");
    assert_eq!(peak(&running(&dir.path().join("log"))), 3);
}
