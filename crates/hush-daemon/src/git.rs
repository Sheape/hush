use hush_core::agent::Checkout;
use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
};
use tokio::{process::Command, sync::Mutex};

pub fn checkout(dir: &Path) -> Option<Checkout> {
    let dot_git = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    let (git_dir, worktree) = if dot_git.is_dir() {
        (dot_git, false)
    } else {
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

fn read(path: &Path) -> Option<String> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(4096).read_to_string(&mut text).ok()?;
    Some(text)
}

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

pub async fn add_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    let added = {
        let _turn = ONE_AT_A_TIME.lock().await;
        git(repo, &["worktree", "add", "-b", branch], path.as_os_str()).await
    };
    if added.is_err() {
        remove_new_worktree(repo, path, branch).await;
    }
    added
}

pub async fn remove_new_worktree(repo: &Path, path: &Path, branch: &str) {
    let _turn = ONE_AT_A_TIME.lock().await;
    let removed = git(repo, &["worktree", "remove"], path.as_os_str()).await;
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
