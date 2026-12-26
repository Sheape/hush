//! Lets a harness hook ask hush a question.
//!
//! Some harnesses ask for approval by running a command with the question on stdin
//! and reading the decision from stdout. That command is `hush relay <socket>`: it
//! passes stdin to the adapter over a Unix socket and prints what comes back. The
//! adapter holds the connection open while the user decides.

use std::{io, os::unix::net::UnixStream, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Interest},
    net::UnixListener,
    sync::mpsc,
};

/// The hook's side. Blocks until the adapter answers.
pub fn run(socket: &Path, mut input: impl io::Read, mut output: impl io::Write) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    io::copy(&mut input, &mut stream)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    // An empty answer means the adapter went away. Reporting an error lets the hook's
    // own failure handling apply rather than passing silence off as consent.
    if io::copy(&mut stream, &mut output)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    output.flush()
}

/// A question from a hook. Dropping it unanswered makes the hook fail.
pub struct Asked {
    pub input: Vec<u8>,
    stream: tokio::net::UnixStream,
}

impl Asked {
    pub async fn answer(mut self, output: &[u8]) -> io::Result<()> {
        self.stream.write_all(output).await?;
        self.stream.shutdown().await
    }

    /// Wait until the hook is gone, for example because the harness ended it. Nobody
    /// reads an answer after that.
    pub async fn gone(&self) {
        // The socket stays writable, so its closing cannot be awaited, only noticed.
        while let Ok(ready) = self.stream.ready(Interest::WRITABLE).await {
            if ready.is_write_closed() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

/// The adapter's side: listen until the receiver is dropped.
pub fn listen(socket: &Path) -> io::Result<mpsc::Receiver<Asked>> {
    const MAX_INPUT: u64 = 16 * 1024 * 1024;
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let stream = tokio::select! {
                _ = tx.closed() => return,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(error) => {
                        tracing::warn!(%error, "hook relay stopped");
                        return;
                    }
                },
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut stream = stream;
                let mut input = Vec::new();
                if (&mut stream)
                    .take(MAX_INPUT)
                    .read_to_end(&mut input)
                    .await
                    .is_ok()
                {
                    let _ = tx.send(Asked { input, stream }).await;
                }
            });
        }
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers_reach_the_hook_and_silence_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s");
        let mut asked = listen(&socket).unwrap();
        let ask = |socket: std::path::PathBuf| {
            tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                run(&socket, &b"may I?"[..], &mut out).map(|()| out)
            })
        };

        let hook = ask(socket.clone());
        let question = asked.recv().await.unwrap();
        assert_eq!(question.input, b"may I?");
        question.answer(b"yes").await.unwrap();
        assert_eq!(hook.await.unwrap().unwrap(), b"yes");

        let hook = ask(socket);
        drop(asked.recv().await.unwrap());
        assert!(hook.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn a_hook_that_was_ended_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s");
        let mut asked = listen(&socket).unwrap();
        let mut hook = UnixStream::connect(&socket).unwrap();
        io::Write::write_all(&mut hook, b"may I?").unwrap();
        hook.shutdown(std::net::Shutdown::Write).unwrap();
        let question = asked.recv().await.unwrap();
        let soon = Duration::from_millis(600);
        let waiting = tokio::time::timeout(soon, question.gone()).await;
        assert!(waiting.is_err(), "the hook is still there");
        drop(hook);
        tokio::time::timeout(soon, question.gone()).await.unwrap();
    }
}
