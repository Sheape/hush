use hush_core::{
    fleet::CoreSet,
    ids::{AgentId, JobId},
};
use std::{
    collections::BTreeSet,
    fmt, io,
    process::{Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    owner: String,
    unit: String,
}

impl Scope {
    pub fn agent(id: AgentId) -> Self {
        Self::new(format!("hush-agent-{id}"))
    }

    pub fn job(id: JobId) -> Self {
        Self::new(format!("hush-job-{id}"))
    }

    fn new(owner: String) -> Self {
        static STARTS: AtomicU32 = AtomicU32::new(0);
        let start = STARTS.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let seconds = now.unwrap_or_default().as_secs();
        let unit = format!("{owner}-{seconds:x}.{start}.scope");
        Self { owner, unit }
    }

    pub fn unit(&self) -> &str {
        &self.unit
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.unit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    Bound(CoreSet),
    Reserved,
}

#[derive(Debug, Clone)]
pub struct Scopes {
    systemd_run: Option<Vec<String>>,
    taskset: bool,
}

const MARK: &str = "HUSH_SCOPE";

impl Scopes {
    pub async fn detect() -> Self {
        if !cfg!(target_os = "linux") {
            return Self {
                systemd_run: None,
                taskset: false,
            };
        }
        let works = async |line: &str| {
            let run = output(&words(line)).await;
            run.is_ok_and(|out| out.status.success())
        };
        let base = "systemd-run --user --scope --quiet --collect --slice=hush.slice";
        let mut systemd_run = None;
        for line in [&format!("{base} --expand-environment=no"), base] {
            if works(&format!("{line} -- true")).await {
                systemd_run = Some(words(line));
                break;
            }
        }
        Self {
            systemd_run,
            taskset: works("taskset -p 1").await,
        }
    }

    pub fn wrapper(&self, scope: &Scope, cores: Option<&CoreSet>) -> Vec<String> {
        if !cfg!(target_os = "linux") {
            return vec![];
        }
        let mut argv = match &self.systemd_run {
            Some(run) => {
                let mut argv = run.clone();
                argv.extend(["--description=hush".into(), "-u".into(), scope.unit.clone()]);
                argv.push("--".into());
                argv
            }
            None => vec!["env".into(), format!("{MARK}={scope}")],
        };
        if let Some(cores) = cores.filter(|c| self.taskset && !c.is_empty()) {
            argv.extend(["taskset".into(), "-c".into(), cores.to_string()]);
        }
        argv
    }

    pub async fn pin(&self, scope: &Scope, cores: Option<&CoreSet>) -> io::Result<Hold> {
        if !cfg!(target_os = "linux") {
            return Ok(Hold::Reserved);
        }
        let mut moved = BTreeSet::new();
        loop {
            let threads = proc::threads(&self.members(scope).await?);
            let fresh: Vec<u32> = threads.difference(&moved).copied().collect();
            if fresh.is_empty() {
                let effective = proc::allowed(&threads);
                if effective.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("nothing is running in {scope}"),
                    ));
                }
                return Ok(Hold::Bound(effective));
            }
            for thread in &fresh {
                proc::bind(*thread, cores)?;
            }
            moved.extend(fresh);
        }
    }

    pub async fn kill(&self, scope: &Scope) -> io::Result<()> {
        const STEP: Duration = Duration::from_millis(50);
        let mut left = self.members(scope).await?;
        for (signal, patience) in [
            (libc::SIGTERM, Duration::from_secs(2)),
            (libc::SIGKILL, Duration::from_secs(5)),
        ] {
            let started = Instant::now();
            let mut told = BTreeSet::new();
            while !left.is_empty() && started.elapsed() < patience {
                for pid in left.iter().filter(|p| told.insert(**p)) {
                    // SAFETY: kill has no memory effects.
                    unsafe { libc::kill(*pid as libc::pid_t, signal) };
                }
                tokio::time::sleep(STEP).await;
                left = self.members(scope).await?;
            }
        }
        match left.len() {
            0 => Ok(()),
            n => Err(io::Error::other(format!(
                "{n} processes in {scope} do not end"
            ))),
        }
    }

    async fn members(&self, scope: &Scope) -> io::Result<Vec<u32>> {
        if !cfg!(target_os = "linux") {
            return Ok(vec![]);
        }
        if self.systemd_run.is_none() {
            return Ok(proc::marked(&format!("{MARK}={}-", scope.owner)));
        }
        let pattern = format!("{}-*.scope", scope.owner);
        let show = words("systemctl --user show --property=ControlGroup --value --");
        let out = output(&[show, vec![pattern]].concat()).await?;
        let groups = String::from_utf8_lossy(&out.stdout);
        let procs = groups.lines().filter(|g| g.starts_with('/')).map(|g| {
            std::fs::read_to_string(format!("/sys/fs/cgroup{g}/cgroup.procs")).unwrap_or_default()
        });
        let pids = procs.collect::<String>();
        Ok(pids.lines().filter_map(|p| p.parse().ok()).collect())
    }
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(Into::into).collect()
}

async fn output(argv: &[String]) -> io::Result<Output> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).stdin(Stdio::null()).kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .map_err(|_| io::Error::other(format!("{} does not answer", argv[0])))?
}

mod proc {
    use super::*;
    use std::fs;

    pub fn marked(mark: &str) -> Vec<u32> {
        let has_mark = |pid: &u32| {
            let env = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            env.split(|b| *b == 0)
                .any(|v| v.starts_with(mark.as_bytes()))
        };
        numbers("/proc").filter(has_mark).collect()
    }

    pub fn threads(pids: &[u32]) -> BTreeSet<u32> {
        let tasks = |pid: &u32| numbers(&format!("/proc/{pid}/task"));
        pids.iter().flat_map(tasks).collect()
    }

    pub fn allowed(threads: &BTreeSet<u32>) -> CoreSet {
        let mut cores = BTreeSet::new();
        for thread in threads {
            let status = fs::read_to_string(format!("/proc/{thread}/status")).unwrap_or_default();
            let list = status
                .lines()
                .find_map(|l| l.strip_prefix("Cpus_allowed_list:"));
            if let Some(Ok(set)) = list.map(str::parse::<CoreSet>) {
                cores.extend(set.iter());
            }
        }
        cores.into_iter().collect()
    }

    #[cfg(target_os = "linux")]
    pub fn bind(thread: u32, cores: Option<&CoreSet>) -> io::Result<()> {
        let mut mask = [if cores.is_none() { u64::MAX } else { 0 }; 64];
        for core in cores.into_iter().flat_map(CoreSet::iter) {
            if let Some(word) = mask.get_mut(usize::from(core / 64)) {
                *word |= 1 << (core % 64);
            }
        }
        // SAFETY: the kernel only reads the mask, whose size in bytes is given. It
        // accepts any length, also beyond `cpu_set_t`.
        let done = unsafe {
            libc::sched_setaffinity(
                thread as libc::pid_t,
                size_of_val(&mask),
                mask.as_ptr().cast(),
            )
        };
        match io::Error::last_os_error() {
            _ if done == 0 => Ok(()),
            gone if gone.raw_os_error() == Some(libc::ESRCH) => Ok(()),
            e => Err(e),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn bind(_: u32, _: Option<&CoreSet>) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn numbers(dir: &str) -> impl Iterator<Item = u32> + use<> {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        entries.filter_map(|e| e.file_name().to_str()?.parse().ok())
    }
}
