//! Running one command on a machine that needs no daemon, with the project's files.
//!
//! ```text
//! Syncing   lock the machine's copy of the project, send what changed
//! Running   output arrives as it is printed
//! Exited    results asked for are copied back first
//! ```
//!
//! Everything hangs on one `sh` per job that ends the command's process tree as soon as
//! its stdin closes, see `job/run.sh`. So a cancelled job, a dropped [`JobHandle`], a
//! daemon that dies and a lost connection all end the same way.

mod fetch;
mod output;
mod preflight;
mod ship;

pub use preflight::{Preflight, Tool, preflight};

use crate::{
    cores::{Scope, build_env},
    ssh::{Host, Script, SshError, quote},
};
use hush_core::{
    fleet::{CoreSet, JobState},
    ids::JobId,
};
use output::Chunks;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, Command},
    sync::{mpsc, oneshot},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// This machine. The command runs in the project itself.
    Local,
    /// A machine reached with ssh. The command runs in a copy of the project kept there.
    Ssh(Host),
}

#[derive(Debug, Clone)]
pub struct JobSpec {
    pub id: JobId,
    /// Where to run. For another machine it must be in a git repository: git decides
    /// which files travel.
    pub cwd: PathBuf,
    /// The command and its arguments, taken literally. For pipes and such ask for a
    /// shell: `["sh", "-c", "..."]`.
    pub argv: Vec<String>,
    /// Cores to run on. Linux keeps to them; elsewhere they only set how many jobs
    /// build tools are told to run.
    pub cores: Option<CoreSet>,
    /// Files and folders below `cwd` to copy back afterwards, also when the command
    /// failed: test reports are wanted most then.
    pub fetch: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Files to send although they look like secrets, relative to the project's root.
    pub include: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    /// `Exited`, `Cancelled` or `Failed` is always the last event.
    State(JobState),
    /// What the command printed, stdout and stderr together in order of arrival. Split
    /// only between characters; bytes that are not UTF-8 are replaced.
    Output(String),
    /// Something the agent should know, such as files that were left out.
    Note(String),
}

/// Ends the job when dropped. The last event comes once its processes are gone.
#[derive(Debug)]
pub struct JobHandle {
    _alive: oneshot::Sender<()>,
}

impl JobHandle {
    pub fn cancel(self) {}
}

/// Start a job. Whatever goes wrong is reported as [`JobState::Failed`].
///
/// Events must be read: the command waits when some hundred kilobytes of output are
/// pending. Dropping the receiver discards them and lets the job run on.
pub fn start(target: Target, spec: JobSpec) -> (JobHandle, mpsc::Receiver<JobEvent>) {
    let (alive, cancelled) = oneshot::channel();
    let (events, receiver) = mpsc::channel(32);
    tokio::spawn(async move {
        let notes = Notes(events);
        let mut session = None;
        let end = tokio::select! {
            biased;
            _ = cancelled => JobState::Cancelled,
            end = work(&target, &spec, &mut session, &notes) => match end {
                Ok(code) => JobState::Exited { code },
                Err(reason) => JobState::Failed { reason },
            },
        };
        if let Some(session) = session {
            session.close().await;
        }
        notes.state(end).await;
    });
    (JobHandle { _alive: alive }, receiver)
}

struct Notes(mpsc::Sender<JobEvent>);

// Nobody listening is fine: a job may be run for its effects.
impl Notes {
    async fn say(&self, text: String) {
        let _ = self.0.send(JobEvent::Note(text)).await;
    }
    async fn state(&self, state: JobState) {
        let _ = self.0.send(JobEvent::State(state)).await;
    }
    async fn output(&self, text: String) {
        if !text.is_empty() {
            let _ = self.0.send(JobEvent::Output(text)).await;
        }
    }
}

/// Copies of projects on other machines, below the home folder.
const WORK: &str = ".cache/hush/work";

/// Tools installed by a user are often only on the PATH of a login shell. The marker is
/// there because startup files may print whatever they like.
const LOGIN_PATH: &str = r#"
login=$("${SHELL:-/bin/sh}" -lic 'printf "\nhush-path %s\n" "$PATH"' </dev/null 2>/dev/null |
  sed -n 's/^hush-path //p' | tail -n 1)
PATH=${login:-$PATH}; export PATH
"#;

impl Target {
    fn shell(&self) -> (Command, String) {
        match self {
            Self::Ssh(host) => (host.shared(), host.to_string()),
            Self::Local => {
                let mut sh = Command::new("sh");
                sh.arg("-s")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                // SAFETY: setsid is async-signal-safe. A session of its own keeps an
                // interactive login shell away from the daemon's terminal.
                unsafe {
                    sh.pre_exec(|| {
                        libc::setsid();
                        Ok(())
                    });
                }
                (sh, "this machine".into())
            }
        }
    }
}

async fn work(
    target: &Target,
    spec: &JobSpec,
    session: &mut Option<Session>,
    notes: &Notes,
) -> Result<i32, String> {
    let fetch = spec.fetch.iter().map(|p| fetch::check(p));
    let fetch = fetch.collect::<Result<Vec<PathBuf>, String>>()?;
    let remote = match target {
        Target::Local => None,
        Target::Ssh(host) => {
            notes.state(JobState::Syncing).await;
            Some((host, ship::Project::find(&spec.cwd).await?))
        }
    };
    let script = match &remote {
        Some((_, project)) => script(spec, &project.workspace(), &project.folder)?,
        None => {
            let folder = spec
                .cwd
                .canonicalize()
                .map_err(|e| format!("cannot open {}: {e}", spec.cwd.display()))?;
            let folder = folder.to_str().ok_or("the folder's name is not UTF-8")?;
            script(spec, "", folder)?
        }
    };

    let session = session.insert(Session::open(target, &script).await?);
    session.lock(notes).await?;
    if let Some((host, project)) = &remote {
        project.ship(host, &spec.include, notes).await?;
    }
    session.run();
    notes.state(JobState::Running).await;
    let code = session.output(notes).await?;
    if let Some((host, project)) = &remote
        && !fetch.is_empty()
    {
        let tree = format!("{WORK}/{}/tree", project.workspace());
        fetch::fetch(host, (&tree, &project.folder), &spec.cwd, fetch, notes).await;
    }
    Ok(code)
}

fn script(spec: &JobSpec, name: &str, folder: &str) -> Result<String, String> {
    const RUN: &str = include_str!("job/run.sh");
    if spec.argv.is_empty() {
        return Err("no command given".into());
    }
    let quoted = |text: &str| quote(text).ok_or("the command or its settings hold a NUL byte");
    let mut env = match &spec.cores {
        Some(cores) => build_env(cores.len(), None),
        None => vec![],
    };
    env.extend(spec.env.iter().cloned());
    let mut exports = String::new();
    for (key, value) in &env {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let first = key.bytes().next();
        if first.is_none_or(|b| b.is_ascii_digit()) || !key.bytes().all(plain) {
            return Err(format!("`{key}` is not a variable name"));
        }
        exports += &format!("export {key}={}\n", quoted(value)?);
    }
    let argv: Result<Vec<String>, _> = spec.argv.iter().map(|a| quoted(a)).collect();
    let scope = Scope::job(spec.id);
    Ok(format!(
        "name={} folder={} unit={scope} cores={}\n\
         hush_env() {{ :\n{exports}}}\n\
         set -- {}\n{LOGIN_PATH}\n{RUN}",
        quoted(name)?,
        quoted(folder)?,
        spec.cores.clone().unwrap_or_default(),
        argv?.join(" "),
    ))
}

/// The shell that runs `job/run.sh`.
struct Session {
    script: Script,
    /// Tells the task that owns stdin to start the command.
    run: Option<oneshot::Sender<()>>,
    pulse: tokio::task::JoinHandle<()>,
}

impl Session {
    async fn open(target: &Target, body: &str) -> Result<Self, String> {
        let (mut command, name) = target.shell();
        // Killed outright, `sh` could not end the command. Closing stdin is enough.
        command.kill_on_drop(false);
        let mut script = Script::start(command, &name, body, Duration::from_secs(60))
            .await
            .map_err(|e: SshError| e.to_string())?;
        let stdin = script.stdin.take().expect("not taken yet");
        let (run, told) = oneshot::channel();
        Ok(Self {
            script,
            run: Some(run),
            pulse: tokio::spawn(pulse(stdin, told)),
        })
    }

    /// Wait until no other job uses the same copy of the project.
    async fn lock(&mut self, notes: &Notes) -> Result<(), String> {
        const LOGIN: Duration = Duration::from_secs(60);
        let mut waiting = false;
        loop {
            let line = match waiting {
                true => self.script.line().await,
                false => tokio::time::timeout(LOGIN, self.script.line())
                    .await
                    .map_err(|_| "its login shell does not finish starting".to_string())?,
            };
            match line.as_deref() {
                Some("locked") => return Ok(()),
                Some("waiting") => {
                    waiting = true;
                    let text = "waiting for another job on this project";
                    notes.say(text.into()).await;
                }
                Some("unbound") => {
                    let text = "taskset is missing there, so the job may use every core";
                    notes.say(text.into()).await;
                }
                Some(line) => {
                    if let Some(why) = line.strip_prefix("failed ") {
                        return Err(why.into());
                    }
                }
                None => return Err(self.script.ending.failure(true).await.to_string()),
            }
        }
    }

    fn run(&mut self) {
        if let Some(run) = self.run.take() {
            let _ = run.send(());
        }
    }

    /// Pass on output until the command ends, and return its exit code.
    async fn output(&mut self, notes: &Notes) -> Result<i32, String> {
        let mut chunks = Chunks::new(self.script.ending.mark.clone());
        let mut buffer = vec![0; 16 * 1024];
        while let Ok(n @ 1..) = self.script.stdout.read(&mut buffer).await {
            let (text, code) = chunks.push(&buffer[..n]);
            notes.output(text).await;
            if let Some(code) = code {
                return Ok(code);
            }
        }
        notes.output(chunks.rest()).await;
        Err(self.script.ending.failure(true).await.to_string())
    }

    /// Close stdin, which ends whatever still runs, and wait until it has.
    async fn close(self) {
        self.pulse.abort();
        let _ = self.pulse.await;
        // Unread output would keep the shell from ending.
        let mut stdout = self.script.stdout;
        let drain = tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        });
        // Longer than the shell takes to end the most stubborn command. Without contact
        // the machine over there ends it alone.
        self.script.ending.close(Duration::from_secs(20)).await;
        drain.abort();
    }
}

/// Keeps telling the other end that this one is alive.
async fn pulse(mut stdin: ChildStdin, mut run: oneshot::Receiver<()>) {
    let mut waiting = true;
    loop {
        let line: &[u8] = tokio::select! {
            told = &mut run, if waiting => {
                waiting = false;
                match told {
                    Ok(()) => b"run\n",
                    Err(_) => return,
                }
            }
            () = tokio::time::sleep(Duration::from_secs(15)) => b"\n",
        };
        if stdin.write_all(line).await.is_err() {
            return;
        }
    }
}
