//! Machines, their cores and memory, who holds which core, and dispatched jobs.

use crate::{harness::HarnessStatus, ids::*, time::Timestamp};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt, str::FromStr};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
    pub link: MachineLink,
    /// Agents may send compile jobs here.
    pub accepts_jobs: bool,
    #[serde(default)]
    pub info: Option<MachineInfo>,
    pub status: MachineStatus,
    pub harnesses: Vec<HarnessStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineLink {
    /// The machine the daemon itself runs on.
    Local,
    /// Another hush daemon.
    Daemon { address: String },
    /// No daemon there: hush probes it and runs jobs over ssh.
    Ssh {
        destination: String,
        #[serde(default)]
        port: Option<u16>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MachineStatus {
    Connecting,
    Online,
    Offline { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    pub hostname: String,
    pub os: Os,
    pub arch: String,
    pub cpu_model: String,
    pub cores: Vec<Core>,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    MacOs,
    Linux,
}

impl Os {
    /// Linux binds a process to its cores. macOS has no such call on Apple
    /// Silicon, so a lease there only reserves the cores among hush's agents.
    pub fn enforces_leases(self) -> bool {
        matches!(self, Self::Linux)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Core {
    pub index: u16,
    /// Lowest index among the logical cores of the same physical core. Hyperthreads
    /// share one, and are not always neighbours.
    pub physical: u16,
    pub class: CoreClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreClass {
    Performance,
    Efficiency,
    LowPower,
    /// All cores alike, or the machine does not say.
    Uniform,
}

/// One reading of a machine. Never stored: clients keep a short history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineSample {
    pub machine: MachineId,
    pub at: Timestamp,
    /// Busy percent by position in [`MachineInfo::cores`]. Empty when the machine
    /// can only report a total.
    pub cores: Vec<f32>,
    pub cpu_percent: f32,
    pub load1: f32,
    pub memory_used: u64,
    pub memory_total: u64,
    pub agents: Vec<AgentLoad>,
}

/// What one agent's whole process tree is using.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentLoad {
    pub agent: AgentId,
    /// 100 is one full core. Can exceed the sum of `cores`: processes that lived too
    /// briefly to be seen, as compilers do, are counted but have no known core.
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub processes: u32,
    /// Core index and percent of that core. Only Linux says which core a process
    /// ran on, so this is empty on macOS rather than guessed.
    pub cores: Vec<(u16, f32)>,
}

/// A set of logical core indices. Text form is the kernel's: `0-3,8`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct CoreSet(BTreeSet<u16>);

impl CoreSet {
    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.0.iter().copied()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn contains(&self, core: u16) -> bool {
        self.0.contains(&core)
    }
    pub fn overlaps(&self, other: &CoreSet) -> bool {
        !self.0.is_disjoint(&other.0)
    }
}

impl FromIterator<u16> for CoreSet {
    fn from_iter<I: IntoIterator<Item = u16>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl fmt::Display for CoreSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut iter = self.iter().peekable();
        let mut first = true;
        while let Some(start) = iter.next() {
            let mut end = start;
            while iter.peek().is_some_and(|n| *n == end + 1) {
                end = iter.next().expect("peeked");
            }
            if !first {
                f.write_str(",")?;
            }
            first = false;
            if start == end {
                write!(f, "{start}")?
            } else {
                write!(f, "{start}-{end}")?
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a core list like 0-3,8")]
pub struct BadCoreSet(String);

impl FromStr for CoreSet {
    type Err = BadCoreSet;
    fn from_str(s: &str) -> Result<Self, BadCoreSet> {
        let bad = || BadCoreSet(s.to_string());
        let mut set = BTreeSet::new();
        for part in s.trim().split(',').filter(|p| !p.is_empty()) {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let a: u16 = a.trim().parse().map_err(|_| bad())?;
            let b: u16 = b.trim().parse().map_err(|_| bad())?;
            // Bounded so a typo cannot allocate millions of entries.
            if b < a || b >= 4096 {
                return Err(bad());
            }
            set.extend(a..=b);
        }
        Ok(Self(set))
    }
}

impl Serialize for CoreSet {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CoreSet {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// An agent's claim on particular cores. Leases on one machine never overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreLease {
    pub id: LeaseId,
    pub machine: MachineId,
    pub agent: AgentId,
    pub cores: CoreSet,
    /// Why it wanted them, shown on hover.
    #[serde(default)]
    pub reason: Option<String>,
    /// Given by the user, so it stays until the user takes it back. One that an agent
    /// claimed itself ends with its turn.
    #[serde(default)]
    pub by_user: bool,
    pub since: Timestamp,
}

/// What an agent asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "want", rename_all = "snake_case")]
pub enum CoreRequest {
    Exact {
        cores: CoreSet,
    },
    /// Any `count` free cores, `prefer`red class first.
    Count {
        count: u16,
        #[serde(default)]
        prefer: Option<CoreClass>,
    },
}

/// A command as it could be typed. Arguments that a shell would take apart are quoted, so
/// that `rm "a b"` does not look like `rm a b`.
pub fn command_line(argv: &[String]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c);
    let words = argv
        .iter()
        .map(|word| match word.is_empty() || !word.chars().all(plain) {
            true => format!("'{}'", word.replace('\'', r"'\''")),
            false => word.clone(),
        });
    words.collect::<Vec<_>>().join(" ")
}

/// A command run on a fleet machine for an agent, usually a build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub machine: MachineId,
    pub agent: Option<AgentId>,
    pub argv: Vec<String>,
    pub cores: Option<CoreSet>,
    pub state: JobState,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobState {
    Syncing,
    Running,
    Exited {
        code: i32,
    },
    Cancelled,
    /// It never ran, or contact was lost and the result is unknown.
    Failed {
        reason: String,
    },
}

impl JobState {
    pub fn is_over(&self) -> bool {
        !matches!(self, Self::Syncing | Self::Running)
    }
}
