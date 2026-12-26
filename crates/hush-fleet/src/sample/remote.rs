//! Keeps the probe running on another machine and asks it for samples.

use super::{SampleError, wire};
use std::{process::ExitStatus, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
};

const SCRIPT: &str = include_str!("../../assets/probe.sh");
const SILENCE: Duration = Duration::from_secs(15);
/// How much of the end of stderr to keep for explaining a failure.
const LAST_WORDS: usize = 4096;

pub struct Remote {
    command: Box<dyn Fn() -> Command + Send + Sync>,
    link: Option<Link>,
    pub wire: wire::Wire,
}

/// Dropping it kills the local process. The probe then finds its input closed and ends.
struct Link {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
    unsent: Vec<u8>,
    /// A sample has been asked for and not arrived. The start of a probe counts.
    waiting: bool,
    said: Vec<u8>,
}

impl Remote {
    pub fn new(command: impl Fn() -> Command + Send + Sync + 'static) -> Self {
        Self {
            command: Box::new(command),
            link: None,
            wire: wire::Wire::new(),
        }
    }

    /// Fills `wire` with the next sample. Connects first when there is no connection,
    /// so calling again after an error tries again.
    ///
    /// Cancel safe: everything that has been sent and received is in `self`.
    pub async fn tick(&mut self) -> Result<(), SampleError> {
        let result = match tokio::time::timeout(SILENCE, self.exchange()).await {
            Ok(result) => result,
            Err(_) => Err(SampleError::Silent),
        };
        if result.is_err() {
            self.link = None;
        }
        result
    }

    async fn exchange(&mut self) -> Result<(), SampleError> {
        let link = match &mut self.link {
            Some(link) => link,
            none => {
                self.wire.restart();
                none.insert(Link::open((self.command)())?)
            }
        };
        if !link.waiting {
            link.unsent.push(b'\n');
            link.waiting = true;
        }
        while !self.wire.advance()? {
            if !link.receive(&mut self.wire).await {
                return Err(link.explain().await);
            }
        }
        link.waiting = false;
        Ok(())
    }
}

impl Link {
    fn open(mut command: Command) -> Result<Self, SampleError> {
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| SampleError::Lost(format!("cannot start ssh: {e}")))?;
        Ok(Self {
            stdin: child.stdin.take().expect("piped"),
            stdout: child.stdout.take().expect("piped"),
            stderr: child.stderr.take().expect("piped"),
            child,
            unsent: [wire::CPU_MODEL, SCRIPT].concat().into_bytes(),
            waiting: true,
            said: Vec::new(),
        })
    }

    /// Moves some bytes in any direction. False when the other side has hung up.
    async fn receive(&mut self, wire: &mut wire::Wire) -> bool {
        let mut chunk = [0; 16 << 10];
        let mut noise = [0; 1 << 10];
        tokio::select! {
            read = self.stdout.read(&mut chunk) => match read {
                Ok(0) | Err(_) => false,
                Ok(n) => {
                    wire.feed(&chunk[..n]);
                    true
                }
            },
            // The end of stderr is no news: stdout ends as well.
            Ok(n @ 1..) = self.stderr.read(&mut noise) => {
                self.remember(&noise[..n]);
                true
            }
            // Nor is a failed write.
            Ok(n) = self.stdin.write(&self.unsent), if !self.unsent.is_empty() => {
                self.unsent.drain(..n);
                true
            }
            else => false,
        }
    }

    fn remember(&mut self, noise: &[u8]) {
        self.said.extend_from_slice(noise);
        let extra = self.said.len().saturating_sub(LAST_WORDS);
        self.said.drain(..extra);
    }

    /// Why it hung up.
    async fn explain(&mut self) -> SampleError {
        let mut status = None;
        let mut noise = Vec::new();
        let end = async {
            let _ = self.stderr.read_to_end(&mut noise).await;
            status = self.child.wait().await.ok();
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), end).await;
        self.remember(&noise);
        explain(&String::from_utf8_lossy(&self.said), status)
    }
}

fn explain(said: &str, status: Option<ExitStatus>) -> SampleError {
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    let last = said.lines().rev().map(wire::printable);
    let last = last.map(|l| l.trim().to_string()).find(|l| !l.is_empty());
    let reason = last.unwrap_or_else(|| match status {
        Some(status) => status.to_string(),
        None => "the connection closed".into(),
    });
    // ssh exits with 255 for its own failures, and otherwise as the probe did.
    if status.and_then(|s| s.code()) != Some(255) {
        return if has(&["is not recognized as"]) {
            SampleError::Unsupported("it has no `sh`".into())
        } else {
            SampleError::Lost(reason)
        };
    }
    if has(&["REMOTE HOST IDENTIFICATION HAS CHANGED"]) {
        SampleError::HostKeyChanged
    } else if has(&["Host key verification failed", "host key is known for"]) {
        SampleError::HostKeyUnknown
    } else if has(&["Permission denied", "Too many authentication failures"]) {
        SampleError::PermissionDenied
    } else {
        SampleError::Unreachable(reason)
    }
}
