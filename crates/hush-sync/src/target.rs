//! One machine's files and commands, here or over ssh.

mod local;
mod remote;

use crate::{places::VARIABLES, tree::Tree};
use hush_core::{fleet::Os, harness::HarnessKind};
use hush_fleet::ssh::{Host, quote};
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

/// Where the work is done. The rest of the crate does not know the difference.
#[derive(Debug, Clone)]
pub enum Target {
    /// This machine. Commands see exactly these variables, so `HOME` and `PATH` must be
    /// those of the user's login shell, and none may come from an agent's session.
    Local(BTreeMap<String, String>),
    Ssh(Host),
}

/// Backups kept, one per apply.
const KEEP: usize = 20;
const QUICK: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct Probe {
    pub os: Os,
    pub vars: BTreeMap<String, String>,
    /// Which of the asked variables have a value. Never the value.
    pub set: BTreeSet<String>,
    pub binaries: BTreeMap<HarnessKind, Binary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    pub path: String,
    /// Behind all links.
    pub real: String,
    /// The first line of `--version`.
    pub version: String,
    /// The mise tool, or `source` for a uv tool that is not from the index.
    pub hint: String,
}

/// What to read at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    File,
    /// Of Claude Code's state file, nothing but the servers.
    Servers,
    Tree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The link's text, if the path itself is a link.
    pub link: Option<String>,
    /// The path behind all links, also when nothing is there yet.
    pub real: String,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Missing,
    File(Vec<u8>),
    /// A folder, asked for as a file.
    Folder,
    Tree(Tree),
    Unreadable(String),
}

/// What is, or shall be, at a path.
#[derive(Debug, Clone, Copy)]
pub enum Item<'a> {
    Nothing,
    File(&'a [u8]),
    /// As the expected old item only its being a folder is checked.
    Tree(&'a Tree),
    Link(&'a str),
}

pub struct Write<'a> {
    pub path: &'a str,
    pub old: Item<'a>,
    pub new: Item<'a>,
    /// hush's folder there.
    pub state: &'a str,
    /// Names the backup: milliseconds, the same for a whole apply.
    pub time: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// The old item is not there any more. Nothing was written.
    #[error("changed while hush was working")]
    Changed,
    #[error("{0}")]
    Failed(String),
}

pub struct Ran {
    pub code: Option<i32>,
    /// Both streams.
    pub output: String,
}

impl Target {
    /// This machine, with the variables of the current process and the PATH that the
    /// user's login shell has.
    pub fn here(path: &str) -> Self {
        // A daemon started from an agent's session would pass its variables on, and
        // Claude Code behaves differently when it finds them.
        let session = [
            "CLAUDECODE",
            "CLAUDE_CODE_",
            "CODEX_",
            "OPENCODE_",
            "PI_CODING_AGENT",
        ];
        let inherited = |name: &str| session.iter().any(|p| name.starts_with(p));
        let mut env: BTreeMap<_, _> = std::env::vars()
            .filter(|(name, _)| VARIABLES.contains(&name.as_str()) || !inherited(name))
            .collect();
        env.insert("PATH".into(), path.into());
        Self::Local(env)
    }

    pub async fn probe(&self, names: &BTreeSet<&str>) -> Result<Probe, String> {
        let bins = HarnessKind::ALL.map(HarnessKind::binary).join(" ");
        let names: Vec<_> = names.iter().copied().collect();
        let script = format!(
            "BINS='{bins}'\nVARS='{}'\nNAMES='{}'\n{}",
            VARIABLES.join(" "),
            names.join(" "),
            include_str!("../assets/probe.sh")
        );
        let out = self.output(&script, QUICK).await?;
        parse_probe(&String::from_utf8_lossy(&out)).ok_or_else(|| "gave no usable answer".into())
    }

    /// All in one round trip.
    pub async fn read(&self, wanted: &[(String, Want)]) -> Result<Vec<Node>, String> {
        if wanted.is_empty() {
            return Ok(vec![]);
        }
        match self {
            Self::Local(_) => {
                let wanted = wanted.to_vec();
                let read = move || wanted.iter().map(|(p, w)| local::read(p, *w)).collect();
                tokio::task::spawn_blocking(read)
                    .await
                    .map_err(|e| e.to_string())
            }
            Self::Ssh(host) => remote::read(host, wanted).await,
        }
    }

    pub async fn write(&self, write: Write<'_>) -> Result<(), WriteError> {
        match self {
            // Short, and never waits for more than another sync.
            Self::Local(_) => local::write(&write),
            Self::Ssh(host) => remote::write(host, &write).await,
        }
    }

    /// Run a shell command with the user's environment.
    pub async fn run(&self, command: &str, limit: Duration) -> Result<Ran, String> {
        let command = quote(command).ok_or("the command holds a NUL")?;
        // The marker tells the command's own words from those of a login shell's files.
        let script = format!("echo hush; sh -c {command} </dev/null 2>&1; printf '\\n%s' $?");
        let out = self.output(&script, limit).await?;
        let out = String::from_utf8_lossy(&out);
        let (output, code) = out.rsplit_once('\n').ok_or("gave no answer")?;
        Ok(Ran {
            code: code.trim().parse().ok(),
            output: output.trim().to_string(),
        })
    }

    /// Standard output of a script after the line `hush`, which it must print first.
    async fn output(&self, script: &str, limit: Duration) -> Result<Vec<u8>, String> {
        let out = match self {
            Self::Local(env) => {
                let mut sh = Command::new("/bin/sh");
                sh.arg("-c").arg(script).env_clear().envs(env);
                sh.stdin(Stdio::null()).kill_on_drop(true);
                if let Some(home) = env.get("HOME") {
                    sh.current_dir(home);
                }
                let out = tokio::time::timeout(limit, sh.output()).await;
                out.map_err(|_| format!("took longer than {} s", limit.as_secs()))?
                    .map_err(|e| e.to_string())?
                    .stdout
            }
            Self::Ssh(host) => {
                // PATH and the like are often set only for login or interactive shells.
                // The shell may be any, so it gets a command that all of them read alike.
                let script = quote(script).ok_or("the script holds a NUL")?;
                let script = format!(
                    "HUSH={script}; export HUSH\n\
                     exec \"${{SHELL:-/bin/sh}}\" -lic 'exec sh -c \"$HUSH\"' </dev/null"
                );
                let out = host.run(&script, b"", limit).await;
                out.map_err(|e| e.to_string())?.stdout
            }
        };
        let start = out.windows(5).position(|w| w == b"hush\n");
        let start = start.ok_or("the login shell did not run the script")?;
        Ok(out[start + 5..].to_vec())
    }
}

fn parse_probe(text: &str) -> Option<Probe> {
    let mut probe = Probe {
        os: Os::Linux,
        vars: BTreeMap::new(),
        set: BTreeSet::new(),
        binaries: BTreeMap::new(),
    };
    let mut ended = false;
    for line in text.lines() {
        match line.split('\t').collect::<Vec<_>>()[..] {
            ["os", "Darwin"] => probe.os = Os::MacOs,
            ["os", "Linux"] => {}
            ["os", _] => return None,
            ["var", name, value] => {
                probe.vars.insert(name.into(), value.into());
            }
            ["set", name] => {
                probe.set.insert(name.into());
            }
            ["bin", name, path, real, version, hint] => {
                let kind = HarnessKind::ALL.into_iter().find(|k| k.binary() == name)?;
                let binary = Binary {
                    path: path.into(),
                    real: if real.is_empty() { path } else { real }.into(),
                    version: version.trim().into(),
                    hint: hint.trim().into(),
                };
                probe.binaries.insert(kind, binary);
            }
            ["end"] => ended = true,
            _ => {}
        }
    }
    ended.then_some(probe)
}

/// The one table of Claude Code's state file that hush looks at, as a file of its own.
fn servers_only(lines: &str) -> Vec<u8> {
    format!("{{\n{}\n}}\n", lines.trim_end().trim_end_matches(',')).into_bytes()
}
