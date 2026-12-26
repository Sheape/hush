//! Child processes: finding, starting, talking to and reliably ending them.

use crate::{HarnessError, Launch};
use serde_json::Value;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::oneshot,
};

/// Variables a surrounding agent session leaks into children. Inherited, they make
/// a harness believe it is nested, or bill the wrong account.
const STRIPPED_PREFIXES: [&str; 6] = [
    "CLAUDECODE",
    "CLAUDE_CODE_",
    "CODEX_",
    "OPENCODE_",
    "PI_CODING_AGENT",
    "HUSH_",
];

/// Settings the user may have exported on purpose. Kept although a prefix matches.
const KEPT: [&str; 8] = [
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CODEX_HOME",
    "OPENCODE_API_KEY",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_DB",
    "PI_CODING_AGENT_DIR",
];

fn strip(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    STRIPPED_PREFIXES.iter().any(|p| name.starts_with(p)) && !KEPT.contains(&name.as_ref())
}

/// Find an executable by name on `path` (a PATH-style list).
pub fn find(binary: &str, path: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .map(|dir| dir.join(binary))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// The PATH the user's login shell has. A daemon started by launchd or systemd gets
/// a bare one that lacks Homebrew, `~/.local/bin` and version managers.
pub async fn login_path() -> std::ffi::OsString {
    const MARK: &str = "__HUSH_PATH__";
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = Command::new(shell);
    // Markers because startup files may print whatever they like.
    cmd.args(["-lic", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(8), cmd.output()).await;
    let found = match out {
        Ok(Ok(out)) => {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.split(MARK)
                .nth(1)
                .filter(|p| !p.is_empty())
                .map(Into::into)
        }
        _ => None,
    };
    found.unwrap_or(inherited)
}

/// Run a short command such as `claude --version` and return its trimmed output.
pub async fn capture(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Captured, HarnessError> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
    clean_env(&mut cmd);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| HarnessError::Timeout(timeout))?
        .map_err(|source| spawn_error(program, source))?;
    Ok(Captured {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn spawn_error(program: &Path, source: std::io::Error) -> HarnessError {
    let program = program.display().to_string();
    match source.kind() {
        std::io::ErrorKind::NotFound => HarnessError::NotInstalled { program },
        _ => HarnessError::Spawn { program, source },
    }
}

fn clean_env(cmd: &mut Command) {
    for (name, _) in std::env::vars_os().filter(|(n, _)| strip(n)) {
        cmd.env_remove(name);
    }
}

/// A harness process speaking newline-delimited JSON over its standard streams.
pub struct JsonProcess {
    pub pid: u32,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    line: Vec<u8>,
    stderr: Option<oneshot::Receiver<String>>,
}

/// Longest line accepted. Tool results can embed whole files and images.
const MAX_LINE: usize = 64 * 1024 * 1024;

impl JsonProcess {
    pub fn spawn(launch: &Launch, args: &[String]) -> Result<Self, HarnessError> {
        let mut argv: Vec<&OsStr> = launch.wrapper.iter().map(OsStr::new).collect();
        argv.push(launch.program.as_os_str());
        argv.extend(args.iter().map(OsStr::new));

        let mut cmd = Command::new(argv[0]);
        cmd.args(&argv[1..])
            .current_dir(&launch.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so signals reach the tools it starts too.
            .process_group(0)
            .kill_on_drop(true);
        clean_env(&mut cmd);
        cmd.envs(launch.env.iter().map(|(k, v)| (k, v)));
        // A daemon started in the background may ignore SIGINT. Children would inherit
        // that, and Freehand could then not be interrupted.
        // SAFETY: `signal` is async-signal-safe and touches no memory of ours.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                Ok(())
            });
        }

        let mut child = cmd.spawn().map_err(|e| spawn_error(&launch.program, e))?;
        let pid = child.id().expect("a child just spawned has a pid");
        let stdin = child.stdin.take();
        let stdout = BufReader::with_capacity(64 * 1024, child.stdout.take().expect("piped"));
        let (tx, rx) = oneshot::channel();
        tokio::spawn(collect_tail(child.stderr.take().expect("piped"), tx));
        Ok(Self {
            pid,
            child,
            stdin,
            stdout,
            line: Vec::new(),
            stderr: Some(rx),
        })
    }

    pub async fn send(&mut self, message: &Value) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec(message)?;
        bytes.push(b'\n');
        self.send_bytes(&bytes).await
    }

    pub async fn send_bytes(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let stdin = self.stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
        stdin.write_all(bytes).await?;
        stdin.flush().await
    }

    /// Signal end of input, which most harnesses take as "finish and exit".
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// The next JSON message, or `None` at end of output. Lines that are not JSON are
    /// skipped: some CLIs print warnings on stdout.
    ///
    /// Cancel safe, so it can sit in a `select!` beside the command channel.
    pub async fn next(&mut self) -> std::io::Result<Option<Value>> {
        while let Some(line) = self.next_line().await? {
            if let Some(value) = parse(&line) {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    /// The next line of any kind, or `None` at end of output. Cancel safe.
    pub async fn next_line(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            let chunk = self.stdout.fill_buf().await?;
            if chunk.is_empty() {
                let last = std::mem::take(&mut self.line);
                return Ok((!last.is_empty()).then_some(last));
            }
            let (used, complete) = match chunk.iter().position(|b| *b == b'\n') {
                Some(end) => (end + 1, true),
                None => (chunk.len(), false),
            };
            self.line.extend_from_slice(&chunk[..used]);
            self.stdout.consume(used);
            if self.line.len() > MAX_LINE {
                return Err(std::io::Error::other(
                    "a line of harness output exceeds 64 MiB",
                ));
            }
            if complete {
                return Ok(Some(std::mem::take(&mut self.line)));
            }
        }
    }

    /// Send a signal to the harness process alone.
    pub fn signal(&self, signal: libc::c_int) {
        // SAFETY: kill has no memory effects. The child has not been reaped while
        // `self.child` still reports an id, so the pid cannot have been reused.
        if self.child.id().is_some() {
            unsafe { libc::kill(self.pid as libc::pid_t, signal) };
        }
    }

    /// Wait for exit. Returns the exit code and the end of stderr.
    pub async fn wait(&mut self) -> (Option<i32>, String) {
        let code = self.child.wait().await.ok().and_then(|s| s.code());
        // A grandchild can keep stderr open after the harness has gone.
        let tail = match self.stderr.take() {
            Some(rx) => tokio::time::timeout(Duration::from_millis(500), rx).await,
            None => return (code, String::new()),
        };
        (code, tail.ok().and_then(Result::ok).unwrap_or_default())
    }

    /// End the whole tree: close stdin, then TERM, then KILL. Descendants are listed
    /// first because some harnesses give each command its own process group.
    pub async fn shutdown(&mut self, grace: Duration) {
        self.close_stdin();
        if tokio::time::timeout(grace, self.child.wait()).await.is_ok() {
            kill_group(self.pid, libc::SIGKILL);
            return;
        }
        let tree = descendants(self.pid).await;
        kill_group(self.pid, libc::SIGTERM);
        tree.iter().for_each(|p| kill_one(*p, libc::SIGTERM));
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            kill_group(self.pid, libc::SIGKILL);
            let _ = self.child.wait().await;
        }
        for p in &tree {
            // A command's group outlives it when it left something in the background.
            kill_group(*p, libc::SIGKILL);
            kill_one(*p, libc::SIGKILL);
        }
    }
}

impl Drop for JsonProcess {
    fn drop(&mut self) {
        // `kill_on_drop` reaches only the harness itself.
        if self.child.id().is_some() {
            kill_group(self.pid, libc::SIGKILL);
        }
    }
}

/// When a process started, in the system's own unit. Together with the pid it names
/// one process for good, since pids are reused. `None` if it is gone.
#[cfg(target_os = "macos")]
pub fn started(pid: u32) -> Option<u64> {
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: a zeroed proc_bsdinfo is valid, and the call writes at most `size` bytes.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let into = (&raw mut info).cast();
        let got = libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, into, size);
        (got == size).then_some(info)?
    };
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(target_os = "linux")]
pub fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before the last `)` may itself hold spaces and brackets. Field 22
    // counts from the pid, and the first one after the name is field 3.
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(22 - 3)?.parse().ok()
}

/// End a harness that outlived the daemon which started it, with its descendants.
/// Does nothing if the pid now belongs to another process.
pub async fn end_orphan(pid: u32, start: u64) {
    if started(pid) != Some(start) {
        return;
    }
    let tree = descendants(pid).await;
    kill_group(pid, libc::SIGTERM);
    for _ in 0..20 {
        if started(pid) != Some(start) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if started(pid) == Some(start) {
        kill_group(pid, libc::SIGKILL);
    }
    tree.iter().for_each(|p| kill_one(*p, libc::SIGKILL));
}

fn parse(line: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    serde_json::from_str(text)
        .inspect_err(|_| tracing::debug!(len = text.len(), "skipped a line that is not JSON"))
        .ok()
}

fn kill_group(pgid: u32, signal: libc::c_int) {
    // SAFETY: no memory effects. The group exists as long as any member does; if it
    // is gone the call fails with ESRCH.
    unsafe { libc::killpg(pgid as libc::pid_t, signal) };
}

fn kill_one(pid: u32, signal: libc::c_int) {
    // SAFETY: as above.
    unsafe { libc::kill(pid as libc::pid_t, signal) };
}

/// Every process below `root`, found with `ps` because it works alike on both OSes.
async fn descendants(root: u32) -> Vec<u32> {
    let Ok(out) = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output()
        .await
    else {
        return vec![];
    };
    let pairs: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect();
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        let parent = found[next];
        found.extend(
            pairs
                .iter()
                .filter(|(_, pp)| *pp == parent)
                .map(|(p, _)| *p),
        );
        next += 1;
    }
    found.split_off(1)
}

/// Keep the last few kilobytes of stderr, for error messages.
async fn collect_tail(mut stderr: tokio::process::ChildStderr, done: oneshot::Sender<String>) {
    const KEEP: usize = 8 * 1024;
    let mut tail: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = stderr.read(&mut buf).await {
        tail.extend_from_slice(&buf[..n]);
        if tail.len() > 2 * KEEP {
            tail.drain(..tail.len() - KEEP);
        }
    }
    let _ = done.send(String::from_utf8_lossy(&tail).trim().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use hush_core::{agent::AgentSpec, harness::*};
    use serde_json::json;

    fn launch(program: &str) -> Launch {
        Launch {
            program: program.into(),
            cwd: std::env::temp_dir(),
            spec: AgentSpec {
                harness: HarnessKind::Pi,
                model: None,
                effort: None,
                permission: Permission::Ask,
            },
            resume: None,
            instructions: None,
            mcp: vec![],
            env: vec![],
            wrapper: vec![],
            scratch: std::env::temp_dir(),
            helper: "/usr/bin/false".into(),
        }
    }

    fn sh(script: &str) -> JsonProcess {
        JsonProcess::spawn(&launch("/bin/sh"), &["-c".into(), script.into()]).unwrap()
    }

    fn alive(pid: u32) -> bool {
        // SAFETY: signal 0 only checks for existence.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    #[tokio::test]
    async fn echoes_json_and_skips_noise() {
        let mut p = sh("echo 'warning: noise'; cat; printf '{\"last\":1}'");
        p.send(&json!({"a": "é"})).await.unwrap();
        p.close_stdin();
        assert_eq!(p.next().await.unwrap(), Some(json!({"a": "é"})));
        assert_eq!(p.next().await.unwrap(), Some(json!({"last": 1})));
        assert_eq!(p.next().await.unwrap(), None);
    }

    #[tokio::test]
    async fn next_is_cancel_safe_mid_line() {
        let mut p = sh("printf '{\"a\":'; sleep 0.3; echo '1}'");
        let early = tokio::time::timeout(Duration::from_millis(100), p.next()).await;
        assert!(early.is_err());
        assert_eq!(p.next().await.unwrap(), Some(json!({"a": 1})));
    }

    #[tokio::test]
    async fn shutdown_reaches_commands_in_their_own_session() {
        // `set -m` puts the sleep in another process group, as Freehand and Codex do.
        let mut p = sh("trap '' TERM; set -m; sleep 60 & echo \"{\\\"pid\\\":$!}\"; wait; wait");
        let pid = p.next().await.unwrap().unwrap()["pid"].as_u64().unwrap() as u32;
        assert!(alive(pid));
        p.shutdown(Duration::from_millis(100)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!alive(pid), "the background command survived");
    }

    #[tokio::test]
    async fn wait_reports_code_and_stderr() {
        let mut p = sh("echo broken >&2; exit 3");
        assert_eq!(p.next().await.unwrap(), None);
        assert_eq!(p.wait().await, (Some(3), "broken".into()));
    }

    #[tokio::test]
    async fn missing_program_is_not_installed() {
        let err = JsonProcess::spawn(&launch("/nope/claude"), &[])
            .err()
            .unwrap();
        assert!(matches!(err, HarnessError::NotInstalled { .. }), "{err}");
    }
}
