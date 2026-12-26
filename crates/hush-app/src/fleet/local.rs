//! The daemon on this machine: finding out whether it runs, and starting it.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{net::UnixStream, process::Command, time::sleep};

/// Returns once a daemon answers on `socket`, having started one if none did. The
/// error is for the user. A started daemon outlives the app, and its agents with it.
pub async fn ensure_running(socket: PathBuf) -> Result<(), String> {
    if answers(&socket).await {
        return Ok(());
    }
    let program = find_program().ok_or(
        "The hush program is not installed. Put `hush` beside the app or on your PATH, then try again.",
    )?;
    let mut daemon = Command::new(&program)
        .arg("daemon")
        .env("HUSH_SOCKET", &socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0) // keys meant for the app's terminal must not reach it
        .spawn()
        .map_err(|e| format!("Cannot start {}: {e}.", program.display()))?;
    for _ in 0..100 {
        if answers(&socket).await {
            return Ok(());
        }
        if let Ok(Some(status)) = daemon.try_wait() {
            return Err(format!(
                "hush stopped right after starting ({status}). Run `hush daemon` in a terminal to see why."
            ));
        }
        sleep(Duration::from_millis(100)).await;
    }
    Err("hush was started but does not answer. Run `hush daemon` in a terminal to see why.".into())
}

async fn answers(socket: &Path) -> bool {
    UnixStream::connect(socket).await.is_ok()
}

/// Beside the app first, so that an app bundle uses the version it came with.
fn find_program() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.with_file_name("hush");
    let on_path = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(beside)
        .chain(std::env::split_paths(&on_path).map(|dir| dir.join("hush")))
        .find(|program| program.is_file())
}

pub fn hostname() -> Option<String> {
    let name = rustix::system::uname()
        .nodename()
        .to_str()
        .ok()?
        .to_string();
    let short = name.split('.').next().unwrap_or(&name);
    (!short.is_empty()).then(|| short.to_string())
}
