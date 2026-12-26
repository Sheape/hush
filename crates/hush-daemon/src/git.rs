//! The little hush knows about git: which branch a folder is on, and making a worktree
//! for agents that must not share files. Everything else is left to the user.

use hush_core::agent::Checkout;
use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
};
use tokio::{process::Command, sync::Mutex};

/// Read which branch `dir` is on. Reads two small files instead of running git, so the
/// hub can do it itself whenever a turn starts or ends.
pub fn checkout(dir: &Path) -> Option<Checkout> {
    let dot_git = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    let (git_dir, worktree) = if dot_git.is_dir() {
        (dot_git, false)
    } else {
        // A linked worktree has a file here that says where its data is.
        let text = read(&dot_git)?;
        let target = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
        (dot_git.parent()?.join(target), true)
    };
    let head = read(&git_dir.join("HEAD"))?;
    let branch = head
        .trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string);
    Some(Checkout { branch, worktree })
}

/// Agents can write here, and the hub waits for this: a pipe in place of a file would
/// never end.
fn read(path: &Path) -> Option<String> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(4096).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Two at once can fail: each looks at all worktrees, also at the half-made other one.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

/// Create a worktree at `path` on the new branch `branch`, from the current commit.
/// Uncommitted changes stay behind.
pub async fn add_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    let added = {
        let _turn = ONE_AT_A_TIME.lock().await;
        git(repo, &["worktree", "add", "-b", branch], path.as_os_str()).await
    };
    if added.is_err() {
        // A hook of the repository can fail when all is made already.
        remove_new_worktree(repo, path, branch).await;
    }
    added
}

/// Take back what [`add_worktree`] made, if nobody has worked there. Nothing is forced, so
/// git keeps a worktree with changes, and a branch with commits of its own.
pub async fn remove_new_worktree(repo: &Path, path: &Path, branch: &str) {
    let _turn = ONE_AT_A_TIME.lock().await;
    let removed = git(repo, &["worktree", "remove"], path.as_os_str()).await;
    // Without a worktree of ours, the branch may not be ours either.
    if removed.is_ok() {
        let _ = git(repo, &["branch", "-d"], branch.as_ref()).await;
    }
}

async fn git(repo: &Path, args: &[&str], last: &OsStr) -> Result<(), String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .arg(last)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("git could not be run: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

/// Turn a title into something valid in a branch name and a path.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "work".into()
    } else {
        out.into()
    }
}
