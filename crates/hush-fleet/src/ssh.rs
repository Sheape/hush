//! Running scripts on machines without a daemon, through the user's own `ssh`, so their
//! config, keys and host checks apply.
//!
//! The remote command line is always the constant `sh -s`: scripts travel on stdin, and
//! values inside them go through [`quote`].

use hush_core::ids::JobId;
use std::{
    fmt,
    fs::{DirBuilder, File},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
    time::Instant,
};

/// Where to connect: an alias from the user's ssh config or `user@host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    destination: String,
    port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not an ssh destination like build-1 or me@build-1")]
pub struct BadHost(String);

/// Why a script did not run to its end, worded for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    #[error("cannot reach {host}: {detail}")]
    Unreachable { host: String, detail: String },
    #[error(
        "{host} refused the login ({detail}). hush cannot type passwords: set up a key so that \
         `ssh {host}` works without asking"
    )]
    Denied { host: String, detail: String },
    #[error(
        "the host key of {host} is not known here. Run `ssh {host}` once in a terminal, compare \
         the fingerprint and accept it"
    )]
    UnknownKey { host: String },
    #[error(
        "the host key of {host} has changed. If you reinstalled that machine, remove the old key \
         with ssh-keygen -R; if not, something may be posing as it"
    )]
    ChangedKey { host: String },
    #[error("lost the connection to {host}: {detail}")]
    Lost { host: String, detail: String },
    #[error("{host} did not answer within {seconds} s{detail}")]
    Timeout {
        host: String,
        seconds: u64,
        detail: String,
    },
    #[error("{host} could not run a script: {detail}")]
    Shell { host: String, detail: String },
}

/// What a script printed and returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    /// The end of it, at most 8 KiB.
    pub stderr: String,
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(port) = self.port {
            write!(f, "-p {port} ")?;
        }
        f.write_str(&self.destination)
    }
}

impl Host {
    pub fn new(destination: &str, port: Option<u16>) -> Result<Self, BadHost> {
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"._:@%-".contains(&b);
        // A leading dash would be read as an option.
        if destination.is_empty() || destination.starts_with('-') || !destination.bytes().all(ok) {
            return Err(BadHost(destination.into()));
        }
        Ok(Self {
            destination: destination.into(),
            port,
        })
    }

    /// `sh -s -- ARGS` on the host, over a connection of its own. Write the script to its
    /// stdin. The remote command line holds nothing but `args`, which must be plain words:
    /// put every other value in the script, through [`quote`].
    pub fn shell(&self, args: &[&str]) -> Command {
        debug_assert!(
            args.iter()
                .all(|a| a.bytes().all(|b| b.is_ascii_alphanumeric()))
        );
        self.command(
            &["ControlMaster=no".into(), "ControlPath=none".into()],
            args,
        )
    }

    /// Run a script with `input` as its stdin, reusing one connection per host.
    ///
    /// Any code the script returns is `Ok`, 255 included. If the connection breaks the
    /// script may have run in part, or still be running.
    pub async fn run(
        &self,
        script: &str,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Output, SshError> {
        Script::run(self.shared(), &self.to_string(), script, input, timeout).await
    }

    /// Like [`Host::shell`], but reusing a connection that stays open for a minute, which
    /// saves about 200 ms each time.
    pub(crate) fn shared(&self) -> Command {
        match runtime_dir() {
            Ok(dir) => self.command(
                &[
                    "ControlMaster=auto".into(),
                    "ControlPersist=60".into(),
                    format!("ControlPath={}/%C", dir.display()),
                    "Compression=yes".into(),
                ],
                &[],
            ),
            Err(e) => {
                tracing::warn!("not reusing ssh connections: {e}");
                self.shell(&[])
            }
        }
    }

    fn command(&self, options: &[String], args: &[&str]) -> Command {
        let common = [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "ForwardAgent=no",
            "ClearAllForwardings=yes",
            "RemoteCommand=none",
        ];
        let mut ssh = Command::new("ssh");
        ssh.arg("-T");
        for option in common.into_iter().chain(options.iter().map(String::as_str)) {
            ssh.args(["-o", option]);
        }
        if let Some(port) = self.port {
            ssh.arg("-p").arg(port.to_string());
        }
        ssh.args(["--", &self.destination, "sh", "-s", "--"])
            .args(args);
        ssh.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ssh.kill_on_drop(true);
        ssh
    }
}

/// Quote a value for a POSIX shell. `None` for text a shell cannot hold.
pub fn quote(value: &str) -> Option<String> {
    (!value.contains('\0')).then(|| format!("'{}'", value.replace('\'', r"'\''")))
}

/// A private directory with a path short enough for sockets, which macOS limits to 104
/// bytes.
pub(crate) fn runtime_dir() -> io::Result<PathBuf> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let root =
        std::env::var_os("HUSH_RUNTIME_ROOT").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    if !root.is_absolute() {
        return Err(io::Error::other("HUSH_RUNTIME_ROOT must be absolute"));
    }
    let dir = root.join(format!("hush-{uid}"));
    match DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    // Anyone can create names in /tmp, so it may not be ours.
    let found = dir.symlink_metadata()?;
    if !found.is_dir() || found.uid() != uid || found.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other(format!(
            "{} is not a private folder of this user",
            dir.display()
        )));
    }
    Ok(dir)
}

/// A running `sh -s`, here or on a host, that has been handed a script.
///
/// The script says when it starts and ends. That hides what login files print, makes
/// stdin safe to use for data (some shells read ahead while loading a script), and tells
/// a script that returned 255 from ssh failing.
pub(crate) struct Script {
    pub stdin: Option<ChildStdin>,
    pub stdout: BufReader<ChildStdout>,
    pub ending: Ending,
}

/// Learns how a [`Script`] ended.
pub(crate) struct Ending {
    child: Child,
    stderr: Tail,
    host: String,
    /// Comes before the exit code, once the script's own output is over.
    pub mark: Vec<u8>,
}

impl Script {
    /// Give `body` to the shell that `command` starts and wait until it runs. The shell
    /// function `hush_end CODE` reports the end while the script itself goes on.
    pub async fn start(
        mut command: Command,
        host: &str,
        body: &str,
        timeout: Duration,
    ) -> Result<Self, SshError> {
        let mut child = command.spawn().map_err(|e| SshError::Shell {
            host: host.into(),
            detail: format!("could not start ssh or sh: {e}"),
        })?;
        let nonce = JobId::new();
        let mut script = Self {
            stdin: child.stdin.take(),
            stdout: BufReader::with_capacity(16 * 1024, child.stdout.take().expect("piped")),
            ending: Ending {
                stderr: Tail::new(child.stderr.take().expect("piped")),
                child,
                host: host.into(),
                mark: format!("\0hush-end {nonce} ").into_bytes(),
            },
        };
        // Functions and one last line, so that a shell has read everything before it runs
        // anything. A subshell, so that `exit` in the body still reports the end.
        let text = format!(
            "hush_end() {{ printf '\\0hush-end {nonce} %s\\n' \"$1\"; }}\n\
             hush_main() (\n{body}\n)\n\
             printf 'hush-ready\\n'; hush_main; hush_end \"$?\"; exit\n"
        );
        let begin = async {
            let stdin = script.stdin.as_mut().expect("just set");
            // Where this fails, reading tells why.
            let _ = stdin.write_all(text.as_bytes()).await;
            while let Some(line) = script.line().await {
                if line.ends_with("hush-ready") {
                    return true;
                }
            }
            false
        };
        match tokio::time::timeout(timeout, begin).await {
            Ok(true) => Ok(script),
            Ok(false) => Err(script.ending.failure(false).await),
            Err(_) => Err(script.ending.too_late(timeout)),
        }
    }

    pub async fn run(
        command: Command,
        host: &str,
        body: &str,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Output, SshError> {
        let deadline = Instant::now() + timeout;
        let mut script = Self::start(command, host, body, timeout).await?;
        let stdin = script.stdin.take();
        let send = async move {
            // A script may end without reading all of it.
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(input).await;
            }
        };
        let mut stdout = Vec::new();
        let read = async { tokio::join!(send, script.stdout.read_to_end(&mut stdout)) };
        match tokio::time::timeout_at(deadline, read).await {
            Ok(_) => script.ending.output(stdout).await,
            Err(_) => Err(script.ending.too_late(timeout)),
        }
    }

    /// The next line, or `None` when the output is over.
    pub async fn line(&mut self) -> Option<String> {
        let mut line = Vec::new();
        let read = self.stdout.read_until(b'\n', &mut line).await;
        (read.is_ok() && !line.is_empty()).then(|| String::from_utf8_lossy(&line).trim_end().into())
    }

    /// Hand stdin to blocking code.
    pub fn blocking_stdin(&mut self) -> io::Result<File> {
        let stdin = self.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(stdin.into_owned_fd()?.into())
    }

    /// Hand stdout to blocking code. What it leaves over goes to [`Ending::output`].
    pub fn blocking_stdout(self) -> io::Result<(impl Read + Send + use<>, Ending)> {
        let read = io::Cursor::new(self.stdout.buffer().to_vec());
        let pipe = File::from(self.stdout.into_inner().into_owned_fd()?);
        Ok((Read::chain(read, pipe), self.ending))
    }
}

impl Ending {
    /// Split the end off `stdout`, which must reach to the end of the output.
    pub async fn output(mut self, mut stdout: Vec<u8>) -> Result<Output, SshError> {
        let mark = stdout
            .windows(self.mark.len())
            .rposition(|w| w == self.mark);
        let code = mark.and_then(|at| {
            let code = String::from_utf8_lossy(&stdout[at + self.mark.len()..]);
            code.strip_suffix('\n')?.parse().ok()
        });
        let (Some(at), Some(code)) = (mark, code) else {
            return Err(self.failure(true).await);
        };
        stdout.truncate(at);
        Ok(Output {
            code,
            stdout,
            stderr: self.stderr.text().await,
        })
    }

    /// Why the output stopped before the script reported its end.
    pub async fn failure(&mut self, started: bool) -> SshError {
        let exit = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        let code = exit.ok().and_then(Result::ok).and_then(|s| s.code());
        let stderr = self.stderr.text().await;
        let host = self.host.clone();
        let detail = last_line(&stderr).unwrap_or_else(|| "it closed without a reason".into());
        // 255 is ssh itself. Anything else came from the login shell over there.
        if code != Some(255) && !started {
            return SshError::Shell { host, detail };
        }
        let said = |text: &str| stderr.contains(text);
        if said("HOST IDENTIFICATION HAS CHANGED") {
            SshError::ChangedKey { host }
        } else if said("Host key verification failed") {
            SshError::UnknownKey { host }
        } else if said("Permission denied (") || said("Too many authentication failures") {
            SshError::Denied { host, detail }
        } else if started {
            SshError::Lost { host, detail }
        } else {
            SshError::Unreachable { host, detail }
        }
    }

    pub fn too_late(&self, timeout: Duration) -> SshError {
        // ssh may have said what it waits for, such as a login page of Tailscale SSH.
        let detail = last_line(&self.stderr.so_far());
        SshError::Timeout {
            host: self.host.clone(),
            seconds: timeout.as_secs(),
            detail: detail.map(|d| format!(": {d}")).unwrap_or_default(),
        }
    }

    /// Wait for the process, and end it if it takes too long.
    pub async fn close(mut self, patience: Duration) {
        if tokio::time::timeout(patience, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }
}

fn last_line(text: &str) -> Option<String> {
    let clean = |l: &str| l.chars().filter(|c| !c.is_control()).take(300).collect();
    let line = text.lines().rfind(|l| !l.trim().is_empty())?;
    Some(clean(line.trim()))
}

/// Keeps the end of a stream.
struct Tail {
    kept: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Tail {
    fn new(mut stream: ChildStderr) -> Self {
        const KEEP: usize = 8 * 1024;
        let kept = Arc::new(Mutex::new(Vec::new()));
        let tail = kept.clone();
        let reader = tokio::spawn(async move {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = stream.read(&mut buf).await {
                let mut tail = tail.lock().expect("no panics while held");
                tail.extend_from_slice(&buf[..n]);
                let excess = tail.len().saturating_sub(KEEP);
                tail.drain(..excess);
            }
        });
        Self { kept, reader }
    }

    /// Everything, once the process has ended. Something it left behind may keep the
    /// stream open, so not for long.
    async fn text(&mut self) -> String {
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut self.reader).await;
        self.so_far()
    }

    fn so_far(&self) -> String {
        let kept = self.kept.lock().expect("no panics while held");
        String::from_utf8_lossy(&kept).into()
    }
}
