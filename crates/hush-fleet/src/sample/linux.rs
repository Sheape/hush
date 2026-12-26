//! Reads this machine's counters from /proc and /sys, by the same rules as the probe
//! script in `assets/probe.sh`.

use super::{
    tracker::{Born, CoreTime, Placed, Tick, Used},
    wire,
};
use hush_core::fleet::{Core, CoreClass, CoreSet, MachineInfo, Os};
use std::{collections::HashMap, fmt::Write, fs::File, io, io::Read};

const CPUS: &str = "/sys/devices/system/cpu";

pub struct Native {
    pub info: MachineInfo,
    pub tick: Tick,
    page: u64,
    online: String,
    seen: HashMap<u32, Seen>,
    round: u64,
    files: Files,
}

struct Seen {
    start: u64,
    ppid: u32,
    name: Vec<u8>,
    round: u64,
    own: u64,
    children: u64,
    memory: u64,
    /// Time by thread, once there has been more than one.
    threads: Vec<(u32, u64)>,
}

impl Default for Native {
    fn default() -> Self {
        let (hostname, arch) = super::uname();
        // SAFETY: only ask for constants.
        let (hz, page) = unsafe {
            (
                libc::sysconf(libc::_SC_CLK_TCK),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        Self {
            info: MachineInfo {
                hostname,
                os: Os::Linux,
                arch,
                cpu_model: cpu_model(),
                cores: Vec::new(),
                memory_bytes: 0,
            },
            tick: Tick {
                hz: hz.max(1) as f64,
                ..Tick::default()
            },
            page: page.max(1) as u64,
            online: String::new(),
            seen: HashMap::new(),
            round: 0,
            files: Files::default(),
        }
    }
}

impl Native {
    pub async fn tick(&mut self) -> io::Result<()> {
        self.tick.clear();
        self.topology();
        self.cores()?;
        self.memory()?;
        if let Ok(load) = self.files.text("/proc/loadavg") {
            let one = load.split(' ').next().and_then(|one| one.parse().ok());
            self.tick.load1 = one.unwrap_or(0.0);
        }
        self.processes()
    }

    fn topology(&mut self) {
        let online = std::fs::read_to_string(format!("{CPUS}/online")).unwrap_or_default();
        if self.info.cores.is_empty() || online != self.online {
            self.info.cores = topology(&online);
            self.online = online;
        }
    }

    fn cores(&mut self) -> io::Result<()> {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // Stands still during sleep, as the counters do.
        // SAFETY: writes to `time`.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
        self.tick.uptime = time.tv_sec as f64 + time.tv_nsec as f64 / 1e9;

        let stat = self.files.text("/proc/stat")?;
        let mut times: Vec<CoreTime> = Vec::with_capacity(self.info.cores.len());
        for line in stat.lines().skip(1).take_while(|l| l.starts_with("cpu")) {
            let mut fields = line[3..].split(' ');
            let Some(index) = fields.next().and_then(|index| index.parse().ok()) else {
                continue;
            };
            let mut ticks = [0u64; 8];
            for (tick, field) in ticks.iter_mut().zip(fields) {
                *tick = field.parse().unwrap_or(0);
            }
            let [user, nice, system, idle, iowait, irq, softirq, steal] = ticks;
            times.push(CoreTime {
                index,
                busy: user + nice + system + irq + softirq + steal,
                idle: idle + iowait,
            });
        }
        self.tick.cores.extend(self.info.cores.iter().map(|core| {
            let time = times.iter().find(|time| time.index == core.index);
            time.copied().unwrap_or(CoreTime {
                index: core.index,
                busy: 0,
                idle: 0,
            })
        }));
        Ok(())
    }

    fn memory(&mut self) -> io::Result<()> {
        let info = self.files.text("/proc/meminfo")?;
        let bytes = |name: &str| {
            let line = info.lines().find_map(|line| line.strip_prefix(name))?;
            let kib: u64 = line.trim().trim_end_matches(" kB").parse().ok()?;
            Some(kib * 1024)
        };
        let total = bytes("MemTotal:").unwrap_or(0);
        let available = bytes("MemAvailable:").or_else(|| bytes("MemFree:"));
        self.info.memory_bytes = total;
        self.tick.memory_total = total;
        self.tick.memory_used = total.saturating_sub(available.unwrap_or(0));
        Ok(())
    }

    fn processes(&mut self) -> io::Result<()> {
        self.round += 1;
        self.tick.whole = self.round == 1;
        for pid in numbers("/proc")? {
            let Some(stat) = self.files.stat(format_args!("/proc/{pid}/stat")) else {
                continue;
            };
            let known = self.seen.get(&pid).filter(|seen| seen.start == stat.start);
            // Starting another program changes the name, and moving to a unit comes
            // right before that.
            if known.is_none_or(|seen| seen.ppid != stat.ppid || seen.name != stat.name) {
                let group = self.files.text(&format!("/proc/{pid}/cgroup"));
                self.tick.born.push(Born {
                    pid,
                    ppid: stat.ppid,
                    start: stat.start,
                    tag: group.ok().and_then(unit),
                });
            }
            let memory = stat.pages * self.page;
            let new = known.is_none();
            let mut seen = match self.seen.remove(&pid).filter(|_| !new) {
                Some(seen) => seen,
                None => Seen {
                    start: stat.start,
                    ppid: 0,
                    name: Vec::new(),
                    round: 0,
                    own: if self.tick.whole { stat.own } else { 0 },
                    children: if self.tick.whole { stat.children } else { 0 },
                    memory: 0,
                    threads: Vec::new(),
                },
            };
            let own = stat.own.saturating_sub(seen.own);
            let children = stat.children.saturating_sub(seen.children);
            if own > 0 || children > 0 || memory != seen.memory {
                self.tick.used.push(Used {
                    pid,
                    own,
                    children,
                    memory,
                });
            }
            if stat.threads > 1 && (own > 0 || self.tick.whole) {
                self.threads(pid, &mut seen);
            } else if own > 0 {
                self.tick.placed.push(Placed {
                    pid,
                    core: stat.core,
                    time: own,
                });
                if stat.threads == 1 {
                    seen.threads.clear();
                }
            }
            seen.ppid = stat.ppid;
            if seen.name != stat.name {
                seen.name = stat.name;
            }
            seen.round = self.round;
            seen.own = stat.own;
            seen.children = stat.children;
            seen.memory = memory;
            self.seen.insert(pid, seen);
        }
        self.seen.retain(|pid, seen| {
            let here = seen.round == self.round;
            if !here {
                self.tick.gone.push(*pid);
            }
            here
        });
        Ok(())
    }

    /// Books each thread's time on the core it was last seen on.
    fn threads(&mut self, pid: u32, seen: &mut Seen) {
        let Ok(tids) = numbers(&format!("/proc/{pid}/task")) else {
            return;
        };
        let before = std::mem::take(&mut seen.threads);
        for tid in tids {
            let path = format_args!("/proc/{pid}/task/{tid}/stat");
            let Some(stat) = self.files.stat(path) else {
                continue;
            };
            seen.threads.push((tid, stat.own));
            let then = match before.binary_search_by_key(&tid, |(tid, _)| *tid) {
                Ok(at) => before[at].1,
                // It was the only one until now.
                Err(_) if tid == pid && before.is_empty() => seen.own,
                Err(_) => 0,
            };
            let time = stat.own.saturating_sub(then);
            if time > 0 && !self.tick.whole {
                self.tick.placed.push(Placed {
                    pid,
                    core: stat.core,
                    time,
                });
            }
        }
        seen.threads.sort_unstable();
    }
}

/// The names in a directory that are numbers.
fn numbers(directory: &str) -> io::Result<impl Iterator<Item = u32> + use<>> {
    let entries = std::fs::read_dir(directory)?;
    Ok(entries.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok()))
}

/// Reads small files into one buffer.
#[derive(Default)]
struct Files {
    path: String,
    bytes: Vec<u8>,
}

/// From `/proc/<pid>/stat`, for a process or a thread.
struct Stat {
    name: Vec<u8>,
    ppid: u32,
    own: u64,
    children: u64,
    threads: u64,
    start: u64,
    pages: u64,
    core: u16,
}

impl Files {
    fn text(&mut self, path: &str) -> io::Result<&str> {
        self.bytes.clear();
        File::open(path)?.read_to_end(&mut self.bytes)?;
        std::str::from_utf8(&self.bytes).map_err(io::Error::other)
    }

    /// `None` when it ended in the meantime.
    fn stat(&mut self, path: std::fmt::Arguments) -> Option<Stat> {
        self.path.clear();
        self.path.write_fmt(path).ok()?;
        // One read gets all of it, so skip looking for the end.
        self.bytes.resize(2048, 0);
        let size = File::open(&self.path).ok()?.read(&mut self.bytes).ok()?;
        // The name is in brackets and may hold any character, brackets too.
        let bytes = &self.bytes[..size];
        let open = bytes.iter().position(|b| *b == b'(')?;
        let close = bytes.iter().rposition(|b| *b == b')')?;
        let rest = std::str::from_utf8(bytes.get(close + 2..)?).ok()?;
        // proc(5) counts from 1, and the state after the name is its field 3.
        let mut fields = rest.split_ascii_whitespace();
        let mut at = 3;
        let mut field = |number: usize| -> Option<u64> {
            let value = fields.nth(number - at)?;
            at = number + 1;
            value.parse().ok()
        };
        Some(Stat {
            name: bytes.get(open + 1..close)?.to_vec(),
            ppid: field(4)? as u32,
            own: field(14)? + field(15)?,
            children: field(16)? + field(17)?,
            threads: field(20)?,
            start: field(22)?,
            pages: field(24)?,
            core: field(39)? as u16,
        })
    }
}

/// The hush unit in the text of a cgroup file, as `probe.sh` finds it.
fn unit(cgroup: &str) -> Option<Box<str>> {
    cgroup
        .split(['/', '\n'])
        .find(|part| {
            part.starts_with("hush-") && (part.ends_with(".scope") || part.ends_with(".service"))
        })
        .map(Into::into)
}

fn topology(online: &str) -> Vec<Core> {
    let list = |path: &str| -> CoreSet {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.parse().unwrap_or_default()
    };
    let cpu = |index: u16, name: &str| format!("{CPUS}/cpu{index}/{name}");
    let online: CoreSet = online.parse().unwrap_or_default();
    let performance = list("/sys/devices/cpu_core/cpus");
    let efficiency = list("/sys/devices/cpu_atom/cpus");
    let low_power = list("/sys/devices/cpu_lowpower/cpus");
    let has_l3 = |index| std::fs::exists(cpu(index, "cache/index3")).unwrap_or(false);
    let any_l3 = online.iter().any(has_l3);
    let capacity = |index| -> Option<u32> {
        let text = std::fs::read_to_string(cpu(index, "cpu_capacity")).ok()?;
        text.trim().parse().ok()
    };
    let most = online.iter().filter_map(capacity).max();
    let least = online.iter().filter_map(capacity).min();

    let class = |index| {
        if performance.contains(index) {
            CoreClass::Performance
        } else if low_power.contains(index) {
            CoreClass::LowPower
        } else if efficiency.contains(index) {
            // Intel's low-power cores sit apart from the others, without their cache.
            if any_l3 && !has_l3(index) {
                CoreClass::LowPower
            } else {
                CoreClass::Efficiency
            }
        } else if most == least {
            CoreClass::Uniform
        } else if capacity(index) == most {
            CoreClass::Performance
        } else {
            CoreClass::Efficiency
        }
    };
    let core = |index| Core {
        index,
        physical: list(&cpu(index, "topology/thread_siblings_list"))
            .iter()
            .next()
            .unwrap_or(index),
        class: class(index),
    };
    online.iter().map(core).collect()
}

/// Arm kernels do not give a name.
fn cpu_model() -> String {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let model = info.lines().find(|line| line.starts_with("model name"));
    let model = model.and_then(|line| line.split_once(':'));
    model.map_or(String::new(), |(_, name)| wire::printable(name.trim()))
}
