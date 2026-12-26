//! The samplers on the machine that runs the tests, with real processes. It may be
//! very busy, so nothing here expects a certain load.

use hush_core::ids::{AgentId, MachineId};
use hush_fleet::sample::{Reading, Root, SampleError, Sampler};
use std::{
    os::unix::process::CommandExt,
    process::{Child, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{process::Command, time::sleep};

/// The probe on this machine, as if ssh had brought it here.
fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    match script {
        "" => command.args(["-s", "--", "tick"]),
        script => command.args(["-c", script]),
    };
    command
}

fn samplers() -> [(&'static str, Sampler); 2] {
    let machine = MachineId::new();
    [
        ("native", Sampler::local(machine)),
        ("probe", Sampler::shell(machine, || sh(""))),
    ]
}

/// A shell script in a process group of its own, which ends with the test.
struct Script(Child);

impl Script {
    fn run(script: &str) -> Self {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", script]).process_group(0);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        Self(command.spawn().unwrap())
    }

    fn root(&self) -> Root {
        Root {
            agent: AgentId::new(),
            pid: Some(self.0.id()),
            scope: None,
        }
    }

    /// Ends it and returns the seconds it and its children used. The script must wait
    /// for its children on SIGTERM, or theirs are lost.
    fn end(&mut self) -> f64 {
        let pid = self.0.id() as i32;
        // SAFETY: signals our own process group, and fills `usage` for our own child.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::kill(-pid, libc::SIGTERM);
            libc::wait4(pid, std::ptr::null_mut(), 0, &mut usage);
            usage
        };
        let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        // SAFETY: only signals our own process group.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

fn is_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "waited for: {what}"
        );
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn both_ways_describe_this_machine_alike() {
    let mut readings = Vec::new();
    for (name, mut sampler) in samplers() {
        let first = sampler.next(&[]).await.unwrap();
        let second = sampler.next(&[]).await.unwrap();
        assert!(second.info.is_none(), "{name}: nothing changed");
        for sample in [&first.sample, &second.sample] {
            assert!(!sample.cores.is_empty());
            assert!(sample.cores.iter().all(|c| (0.0..=100.0).contains(c)));
            assert!(sample.cpu_percent > 0.0, "{name}: somebody runs this test");
            assert!(sample.memory_used > 0 && sample.memory_used < sample.memory_total);
        }
        readings.push(first);
    }
    let [native, probe] = &readings[..] else {
        unreachable!()
    };
    assert_eq!(native.info, probe.info);
    let used = |r: &Reading| r.sample.memory_used as f64 / r.sample.memory_total as f64;
    assert!((used(native) - used(probe)).abs() < 0.2);
}

/// Compares what was sampled with what the system says when the processes are done.
#[tokio::test]
async fn an_agent_is_charged_what_it_used() {
    // One long process, and a series of short ones as in a build.
    let long = "trap exit TERM; sh -c 'while :; do :; done'; true";
    let short =
        "trap exit TERM; while :; do sh -c 'i=0; while [ $i -lt 9999 ]; do i=$((i+1)); done'; done";
    for script in [long, short] {
        for (name, mut sampler) in samplers() {
            sampler.next(&[]).await.unwrap();
            let mut script = Script::run(script);
            let root = [script.root()];
            let mut sampled = 0.0;
            let mut last = Instant::now();
            for _ in 0..8 {
                sleep(Duration::from_millis(400)).await;
                let Reading { sample, .. } = sampler.next(&root).await.unwrap();
                let span = last.elapsed().as_secs_f64();
                last = Instant::now();
                let load = &sample.agents[0];
                sampled += f64::from(load.cpu_percent) / 100.0 * span;
                assert!(load.processes >= 1);
                assert!(load.memory_bytes > 0, "{name}");
                let placed: f32 = load.cores.iter().map(|c| c.1).sum();
                if cfg!(target_os = "macos") {
                    assert!(load.cores.is_empty(), "{name}: it cannot know");
                } else {
                    // Only time that is read a moment after the core's can be extra.
                    assert!(placed <= load.cpu_percent + 5.0, "{name}: {load:?}");
                }
            }
            let real = script.end();
            println!("{name}: sampled {sampled:.2} s of {real:.2} s");
            assert!(sampled > real * 0.6 && sampled < real * 1.4 + 0.1);
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_pinned_process_shows_on_its_core() {
    let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
    let list = status
        .lines()
        .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))
        .unwrap();
    let allowed = list.parse::<hush_core::fleet::CoreSet>().unwrap();
    let pinned = allowed.iter().last().unwrap();
    for (name, mut sampler) in samplers() {
        let script = Script::run(&format!(
            "exec taskset -c {pinned} sh -c 'while :; do :; done'"
        ));
        let root = [script.root()];
        let first = sampler.next(&root).await.unwrap();
        sleep(Duration::from_millis(700)).await;
        let Reading { info, sample } = sampler.next(&root).await.unwrap();
        let info = info.or(first.info).unwrap();
        let at = info.cores.iter().position(|c| c.index == pinned).unwrap();
        let load = &sample.agents[0];
        assert_eq!(load.cores.len(), 1, "{name}: {load:?}");
        let (core, percent) = load.cores[0];
        assert_eq!(core, pinned);
        assert!((load.cpu_percent - percent).abs() < 5.0, "{name}: {load:?}");
        assert!(percent <= sample.cores[at] + 0.1, "{name}: {sample:?}");
    }
}

/// `docker run --privileged`, as making a control group needs root.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "needs root"]
async fn a_scope_is_recognised() {
    let group = std::path::Path::new("/sys/fs/cgroup/hush-test.scope");
    std::fs::create_dir_all(group).unwrap();
    for (name, mut sampler) in samplers() {
        sampler.next(&[]).await.unwrap();
        let script = Script::run(&format!(
            "echo $$ > {}/cgroup.procs; exec sh -c 'sleep 60; :'",
            group.display()
        ));
        sleep(Duration::from_millis(500)).await;
        let root = Root {
            pid: None,
            scope: Some("hush-test.scope".into()),
            ..script.root()
        };
        let sample = sampler.next(&[root]).await.unwrap().sample;
        assert_eq!(sample.agents[0].processes, 2, "{name}");
    }
}

#[tokio::test]
async fn an_orphan_stays_with_its_agent() {
    for (name, mut sampler) in samplers() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("pid");
        // The middle shell is the only link between the agent and the loop.
        // The last `:` keeps bash from turning into the `sleep`.
        let script = Script::run(&format!(
            "sh -c 'sh -c \"while :; do :; done\" & echo $$ > {0}.new; mv {0}.new {0}; wait' 2>/dev/null; sleep 60; :",
            file.display()
        ));
        until("the middle shell", || file.exists()).await;
        let root = [script.root()];
        let load = sampler.next(&root).await.unwrap().sample.agents.remove(0);
        assert_eq!(load.processes, 3, "{name}");

        let middle = std::fs::read_to_string(&file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: a grandchild of this test, which waits in a shell.
        unsafe { libc::kill(middle, libc::SIGKILL) };
        until("its end", || !is_alive(middle as u32)).await;
        for _ in 0..2 {
            sleep(Duration::from_millis(500)).await;
            let load = sampler.next(&root).await.unwrap().sample.agents.remove(0);
            assert_eq!(load.processes, 3, "{name}: agent, sleep, and the orphan");
            assert!(load.cpu_percent > 0.0, "{name}");
        }
    }
}

#[tokio::test]
async fn giving_up_on_a_sample_loses_nothing() {
    for (name, mut sampler) in samplers() {
        let mut readings = 0;
        for wait in (0..).map(|n| Duration::from_millis(1 + n * 7 % 90)) {
            if let Ok(reading) = tokio::time::timeout(wait, sampler.next(&[])).await {
                let reading = reading.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(reading.info.is_some(), readings == 0, "{name}");
                readings += 1;
            }
            if readings == 3 {
                break;
            }
        }
    }
}

#[tokio::test]
async fn a_lost_probe_is_replaced_and_leaves_nothing_behind() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("pid");
    let pid = || -> u32 {
        std::fs::read_to_string(&file)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    };
    // The probe keeps the pid of this shell.
    let script = format!("echo $$ > {}; exec sh -s -- tick", file.display());
    let mut sampler = Sampler::shell(MachineId::new(), move || sh(&script));

    let spinner = Script::run("while :; do :; done");
    let root = [spinner.root()];
    assert!(sampler.next(&root).await.unwrap().info.is_some());
    let first = pid();
    // SAFETY: the probe this test started.
    unsafe { libc::kill(first as i32, libc::SIGKILL) };
    let lost = sampler.next(&root).await;
    assert!(matches!(lost, Err(SampleError::Lost(_))), "{lost:?}");
    let again = sampler.next(&root).await.unwrap();
    assert!(again.info.is_none(), "it is the same machine");
    assert_eq!(again.sample.agents[0].processes, 1);
    let second = pid();
    assert!(first != second && is_alive(second));
    drop(sampler);
    until("the probe to end", || !is_alive(second)).await;
}

#[tokio::test]
async fn failures_say_what_to_do() {
    let error = async |script: &'static str| {
        let mut sampler = Sampler::shell(MachineId::new(), move || sh(script));
        sampler.next(&[]).await.unwrap_err()
    };
    use SampleError::*;
    let e = error(
        "echo 'No ED25519 host key is known for x and you have requested strict checking.
        Host key verification failed.' >&2; exit 255",
    )
    .await;
    assert!(matches!(e, HostKeyUnknown), "{e}");
    let e = error(
        "echo '@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @
        Host key verification failed.' >&2; exit 255",
    )
    .await;
    assert!(matches!(e, HostKeyChanged), "{e}");
    let e = error("echo 'me@x: Permission denied (publickey).' >&2; exit 255").await;
    assert!(matches!(e, PermissionDenied), "{e}");
    let e = error("echo 'ssh: connect to host x port 22: Connection refused' >&2; exit 255").await;
    assert!(
        matches!(&e, Unreachable(why) if why.contains("refused")),
        "{e}"
    );
    let e = error("cat > /dev/null & echo '! 20 unsupported-os'; exit 20").await;
    assert!(matches!(e, Unsupported(_)), "{e}");
    let e = error("exit 127").await;
    assert!(matches!(e, Lost(_)), "{e}");
}

#[tokio::test(start_paused = true)]
async fn a_silent_machine_is_given_up_on() {
    let starts = Arc::new(AtomicU32::new(0));
    let count = starts.clone();
    let mut sampler = Sampler::shell(MachineId::new(), move || {
        count.fetch_add(1, Ordering::Relaxed);
        sh("exec sleep 600")
    });
    for attempt in 1..=2 {
        let start = tokio::time::Instant::now();
        let error = sampler.next(&[]).await.unwrap_err();
        assert!(matches!(error, SampleError::Silent), "{error}");
        assert_eq!(start.elapsed().as_secs(), 15);
        assert_eq!(starts.load(Ordering::Relaxed), attempt);
    }
}

/// `HUSH_TEST_SSH=host cargo test ... live_over_ssh -- --ignored --nocapture`
#[tokio::test]
#[ignore = "needs a machine"]
async fn live_over_ssh() {
    let host = std::env::var("HUSH_TEST_SSH").expect("HUSH_TEST_SSH names a host");
    let host = hush_fleet::ssh::Host::new(&host, None).unwrap();
    let mut sampler = Sampler::ssh(MachineId::new(), host);
    let start = Instant::now();
    let init = Root {
        agent: AgentId::new(),
        pid: Some(1),
        scope: None,
    };
    for _ in 0..3 {
        let reading = sampler.next(std::slice::from_ref(&init)).await.unwrap();
        println!("{:?} {reading:#?}", start.elapsed());
        assert!(reading.sample.agents[0].cpu_percent > 0.0);
    }
}

/// Run with `--release -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement"]
async fn cost_of_a_native_sample() {
    let cpu = || {
        // SAFETY: plain numbers; the test runtime has a single thread.
        unsafe {
            let mut time: libc::timespec = std::mem::zeroed();
            libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time);
            time.tv_sec as f64 * 1e3 + time.tv_nsec as f64 / 1e6
        }
    };
    let init = Root {
        agent: AgentId::new(),
        pid: Some(1),
        scope: None,
    };
    let mut sampler = Sampler::local(MachineId::new());
    let mut processes = 0;
    let mut costs = Vec::new();
    for _ in 0..40 {
        let start = cpu();
        let reading = sampler.next(std::slice::from_ref(&init)).await.unwrap();
        costs.push(cpu() - start);
        processes = reading.sample.agents[0].processes;
    }
    println!("{processes} processes, first {:.2} ms", costs.remove(0));
    costs.sort_by(f64::total_cmp);
    let mean = costs.iter().sum::<f64>() / costs.len() as f64;
    println!(
        "then median {:.2} ms, mean {mean:.2} ms",
        costs[costs.len() / 2]
    );
}
