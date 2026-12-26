//! What a machine is doing: load per core, memory, and how much of it each agent uses.
//!
//! A [`Sampler`] reads this machine's counters itself, or keeps a small script running
//! on another one. Both feed the same bookkeeping, in `tracker`.

mod remote;
mod tracker;
mod wire;

#[cfg_attr(target_os = "macos", path = "sample/macos.rs")]
#[cfg_attr(target_os = "linux", path = "sample/linux.rs")]
mod native;

use crate::ssh::Host;
use hush_core::{
    fleet::{MachineInfo, MachineSample},
    ids::{AgentId, MachineId},
    time::Timestamp,
};
use std::time::Duration;
use tokio::{process::Command, time::Instant};

/// Counters tick 100 times a second, so a shorter look says little.
const SHORTEST: Duration = Duration::from_millis(250);

/// How to recognise an agent's processes: everything in `scope`, and everything that
/// descends from `pid`. The root closest to a process wins, so an agent started by
/// another one is counted by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub agent: AgentId,
    /// Must be alive in the first call that names it. A process that gets the same pid
    /// later is not mistaken for the agent.
    pub pid: Option<u32>,
    /// Whose systemd units are its: `hush-job-<id>` stands for `hush-job-<id>.scope`
    /// and every `hush-job-<id>-*.scope`. A unit's full name works too. Linux only.
    pub scope: Option<String>,
}

impl Root {
    fn owns(&self, unit: &str) -> bool {
        let rest = self.scope.as_deref().and_then(|s| unit.strip_prefix(s));
        rest.is_some_and(|rest| rest.starts_with('-') || matches!(rest, "" | ".scope" | ".service"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// The first time, and when something about the machine changed, such as a core
    /// going offline. `sample.cores` goes with the latest one.
    pub info: Option<MachineInfo>,
    /// `cpu_percent` is of the whole machine, 100 at most. Agents without a living
    /// process are left out.
    pub sample: MachineSample,
}

/// After any of these, calling [`Sampler::next`] again makes a new attempt.
#[derive(Debug, thiserror::Error)]
pub enum SampleError {
    #[error(
        "ssh does not know this machine's host key yet: connect once in a terminal and accept it"
    )]
    HostKeyUnknown,
    #[error(
        "this machine's host key is not the one ssh remembers: check that it is really the same machine, then update known_hosts"
    )]
    HostKeyChanged,
    #[error(
        "the machine refused the login: check the user name and that your ssh key is accepted there"
    )]
    PermissionDenied,
    #[error("cannot reach the machine: {0}")]
    Unreachable(String),
    #[error("hush cannot sample this machine: {0}")]
    Unsupported(String),
    #[error("the machine has not answered for 15 seconds")]
    Silent,
    #[error("sampling stopped: {0}")]
    Lost(String),
    #[error("the machine sent something that is not a sample")]
    Garbled,
    #[error("cannot read this machine's counters: {0}")]
    Local(#[from] std::io::Error),
}

pub struct Sampler {
    meter: Meter,
    source: Source,
    last: Option<Instant>,
}

enum Source {
    Native(Box<native::Native>),
    Remote(Box<remote::Remote>),
}

impl Sampler {
    /// This machine, without any helper process.
    pub fn local(machine: MachineId) -> Self {
        Self::new(machine, Source::Native(Box::default()))
    }

    pub fn ssh(machine: MachineId, host: Host) -> Self {
        Self::shell(machine, move || host.shell(&["tick"]))
    }

    /// A machine reached by any command that behaves like `sh -s -- tick` there.
    pub fn shell(
        machine: MachineId,
        command: impl Fn() -> Command + Send + Sync + 'static,
    ) -> Self {
        Self::new(
            machine,
            Source::Remote(Box::new(remote::Remote::new(command))),
        )
    }

    fn new(machine: MachineId, source: Source) -> Self {
        Self {
            meter: Meter::new(machine),
            source,
            last: None,
        }
    }

    /// Take a sample now. Loads are averages since the previous call. The first call,
    /// and one after an error, takes a moment longer: it needs two looks to compare.
    ///
    /// Cancel safe: a later call picks up where this one stopped. A local sample blocks
    /// the thread for a few milliseconds.
    pub async fn next(&mut self, agents: &[Root]) -> Result<Reading, SampleError> {
        // Two are enough unless the clock there stands still.
        for _ in 0..4 {
            if let Some(last) = self.last {
                tokio::time::sleep_until(last + SHORTEST).await;
            }
            let (info, tick) = match &mut self.source {
                Source::Native(native) => {
                    native.tick().await?;
                    (&native.info, &native.tick)
                }
                Source::Remote(remote) => {
                    remote.tick().await?;
                    (&remote.wire.info, &remote.wire.tick)
                }
            };
            self.last = Some(Instant::now());
            if let Some(reading) = self.meter.read(info, tick, agents) {
                return Ok(reading);
            }
        }
        Err(SampleError::Garbled)
    }
}

/// The readings in recorded probe output. Each piece of it is taken with the agents
/// that were known when it arrived.
pub fn replay<'a>(
    machine: MachineId,
    output: impl IntoIterator<Item = (&'a [u8], &'a [Root])>,
) -> Result<Vec<Reading>, SampleError> {
    let mut wire = wire::Wire::new();
    let mut meter = Meter::new(machine);
    let mut readings = Vec::new();
    for (bytes, agents) in output {
        wire.feed(bytes);
        while wire.advance()? {
            readings.extend(meter.read(&wire.info, &wire.tick, agents));
        }
    }
    Ok(readings)
}

struct Meter {
    machine: MachineId,
    tracker: tracker::Tracker,
    told: Option<MachineInfo>,
}

impl Meter {
    fn new(machine: MachineId) -> Self {
        Self {
            machine,
            tracker: tracker::Tracker::default(),
            told: None,
        }
    }

    fn read(
        &mut self,
        info: &MachineInfo,
        tick: &tracker::Tick,
        agents: &[Root],
    ) -> Option<Reading> {
        let load = self.tracker.advance(tick, agents)?;
        let news = self.told.as_ref() != Some(info);
        if news {
            self.told = Some(info.clone());
        }
        Some(Reading {
            info: news.then(|| info.clone()),
            sample: MachineSample {
                machine: self.machine,
                at: Timestamp::now(),
                cpu_percent: load.cores.iter().sum::<f32>() / load.cores.len().max(1) as f32,
                cores: load.cores,
                load1: tick.load1,
                memory_used: tick.memory_used,
                memory_total: tick.memory_total,
                agents: load.agents,
            },
        })
    }
}

/// `uname -n` and `uname -m`.
fn uname() -> (String, String) {
    // SAFETY: utsname is plain bytes, and uname fills them with C strings.
    let (names, ok) = unsafe {
        let mut names: libc::utsname = std::mem::zeroed();
        let ok = libc::uname(&mut names) == 0;
        (names, ok)
    };
    let text = |field: &[libc::c_char]| {
        let bytes: Vec<u8> = field.iter().map(|c| *c as u8).collect();
        let bytes = bytes.split(|b| *b == 0).next().unwrap_or_default();
        wire::printable(&String::from_utf8_lossy(bytes))
    };
    if ok {
        (text(&names.nodename), text(&names.machine))
    } else {
        Default::default()
    }
}
