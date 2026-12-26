//! Reads this Mac's counters. There is no way to learn which core a process ran on, so
//! `placed` stays empty.

use super::{
    tracker::{Born, CoreTime, Tick, Used},
    wire,
};
use hush_core::fleet::{Core, CoreClass, MachineInfo, Os};
use std::{
    collections::HashMap,
    io,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    time::Duration,
};

pub struct Native {
    pub info: MachineInfo,
    pub tick: Tick,
    host: libc::mach_port_t,
    page: u64,
    list: Vec<u8>,
    seen: HashMap<u32, Seen>,
    round: u64,
}

struct Seen {
    start: u64,
    ppid: u32,
    round: u64,
    /// `None` for processes of other users: macOS tells nothing about them.
    counted: Option<Counted>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Counted {
    own: u64,
    children: u64,
    memory: u64,
}

impl Default for Native {
    #[allow(deprecated)] // libc would rather have the mach2 crate do this
    fn default() -> Self {
        let (hostname, arch) = super::uname();
        Self {
            info: MachineInfo {
                hostname,
                os: Os::MacOs,
                arch,
                cpu_model: brand(),
                cores: Vec::new(),
                memory_bytes: number(c"hw.memsize"),
            },
            tick: Tick {
                // Unit of the times in rusage_info.
                hz: number(c"hw.tbfrequency").max(1) as f64,
                ..Tick::default()
            },
            // SAFETY: no arguments. Every call adds a reference, so it is made once.
            host: unsafe { libc::mach_host_self() },
            page: number(c"hw.pagesize"),
            list: Vec::new(),
            seen: HashMap::new(),
            round: 0,
        }
    }
}

impl Native {
    pub async fn tick(&mut self) -> io::Result<()> {
        self.tick.clear();
        self.cores()?;
        if self.info.cores.len() != self.tick.cores.len() {
            let classes = classes().await;
            let class = |index: u16| classes.get(&index).copied();
            self.info.cores = (0..self.tick.cores.len() as u16)
                .map(|index| Core {
                    index,
                    physical: index,
                    class: class(index).unwrap_or(CoreClass::Uniform),
                })
                .collect();
        }
        self.memory()?;
        let mut load = [0.0; 3];
        // SAFETY: room for the three numbers asked for.
        if unsafe { libc::getloadavg(load.as_mut_ptr(), 3) } > 0 {
            self.tick.load1 = load[0] as f32;
        }
        self.processes()
    }

    #[allow(deprecated)]
    fn cores(&mut self) -> io::Result<()> {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let (mut count, mut words) = (0, 0);
        let mut array: *mut i32 = null_mut();
        // SAFETY: on success the kernel maps `words` integers at `array`, holding
        // `count` structs, and leaves it to us to unmap them.
        unsafe {
            // Stands still during sleep, as the counters do.
            libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut time);
            let error = libc::host_processor_info(
                self.host,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut count,
                &mut array,
                &mut words,
            );
            if error != 0 {
                return Err(mach_error("host_processor_info", error));
            }
            let loads = std::slice::from_raw_parts(
                array.cast::<libc::processor_cpu_load_info>(),
                count as usize,
            );
            self.tick
                .cores
                .extend((0..).zip(loads).map(|(index, load)| {
                    let ticks = |state: i32| u64::from(load.cpu_ticks[state as usize]);
                    CoreTime {
                        index,
                        busy: ticks(libc::CPU_STATE_USER)
                            + ticks(libc::CPU_STATE_SYSTEM)
                            + ticks(libc::CPU_STATE_NICE),
                        idle: ticks(libc::CPU_STATE_IDLE),
                    }
                }));
            libc::vm_deallocate(
                libc::mach_task_self_,
                array as usize,
                words as usize * size_of::<i32>(),
            );
        }
        self.tick.uptime = time.tv_sec as f64 + time.tv_nsec as f64 / 1e9;
        Ok(())
    }

    /// Used memory as Activity Monitor counts it.
    fn memory(&mut self) -> io::Result<()> {
        // SAFETY: plain numbers, and `size` says how many fit.
        let (pages, error) = unsafe {
            let mut pages: libc::vm_statistics64 = zeroed();
            let mut size = libc::HOST_VM_INFO64_COUNT;
            let out = (&raw mut pages).cast();
            let error = libc::host_statistics64(self.host, libc::HOST_VM_INFO64, out, &mut size);
            (pages, error)
        };
        if error != 0 {
            return Err(mach_error("host_statistics64", error));
        }
        let used = u64::from(
            pages
                .internal_page_count
                .saturating_sub(pages.purgeable_count),
        ) + u64::from(pages.wire_count)
            + u64::from(pages.compressor_page_count);
        self.tick.memory_total = self.info.memory_bytes;
        self.tick.memory_used = (used * self.page).min(self.info.memory_bytes);
        Ok(())
    }

    fn processes(&mut self) -> io::Result<()> {
        self.list()?;
        self.round += 1;
        self.tick.whole = self.round == 1;
        // SAFETY: no arguments, cannot fail.
        let me = unsafe { libc::geteuid() };
        for entry in self.list.as_chunks::<{ kinfo::SIZE }>().0 {
            let pid = kinfo::u32(entry, kinfo::PID);
            let ppid = kinfo::u32(entry, kinfo::PPID);
            let start = kinfo::start(entry);
            let readable = me == 0 || kinfo::u32(entry, kinfo::UID) == me;
            let now = if readable { counted(pid) } else { None };

            let seen = self.seen.get(&pid).filter(|seen| seen.start == start);
            if seen.is_none_or(|seen| seen.ppid != ppid) {
                self.tick.born.push(Born {
                    pid,
                    ppid,
                    start,
                    tag: None,
                });
            }
            let before = match seen {
                Some(seen) => seen.counted,
                None if self.tick.whole => now.map(|now| Counted { memory: 0, ..now }),
                None => Some(Counted::default()),
            };
            if let (Some(before), Some(now)) = (before, now)
                && before != now
            {
                self.tick.used.push(Used {
                    pid,
                    own: now.own.saturating_sub(before.own),
                    children: now.children.saturating_sub(before.children),
                    memory: now.memory,
                });
            }
            let seen = Seen {
                start,
                ppid,
                round: self.round,
                counted: now,
            };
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

    /// Fills `list` with one `kinfo_proc` per process.
    fn list(&mut self) -> io::Result<()> {
        let mut name = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
        let mut ask = |out: *mut libc::c_void, size: &mut usize| {
            // SAFETY: writes at most `size` bytes to `out`, or none when it is null.
            let result = unsafe { libc::sysctl(name.as_mut_ptr(), 3, out, size, null_mut(), 0) };
            if result == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        };
        loop {
            self.list.resize(self.list.capacity(), 0);
            let mut size = self.list.len();
            if size > 0 {
                match ask(self.list.as_mut_ptr().cast(), &mut size) {
                    Ok(()) => {
                        self.list.truncate(size);
                        return Ok(());
                    }
                    Err(e) if e.raw_os_error() == Some(libc::ENOMEM) => {}
                    Err(e) => return Err(e),
                }
            }
            ask(null_mut(), &mut size)?;
            // Room for the processes that start in between.
            self.list.reserve(size + size / 4);
        }
    }
}

/// `None` when the process has ended or belongs to someone else.
fn counted(pid: u32) -> Option<Counted> {
    // SAFETY: the buffer is the struct this flavor fills.
    let usage = unsafe {
        let mut usage: libc::rusage_info_v4 = zeroed();
        let out = (&raw mut usage).cast();
        (libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V4, out) == 0).then_some(usage)
    }?;
    Some(Counted {
        own: usage.ri_user_time + usage.ri_system_time,
        children: usage.ri_child_user_time + usage.ri_child_system_time,
        memory: usage.ri_phys_footprint,
    })
}

/// Where things are in `struct kinfo_proc`, which libc lacks. It is the same on Intel
/// and Apple Silicon, and `ps` relies on it.
mod kinfo {
    pub const SIZE: usize = 648;
    pub const PID: usize = 40;
    pub const UID: usize = 420;
    pub const PPID: usize = 560;

    pub fn u32(entry: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(entry[at..at + 4].try_into().expect("four bytes"))
    }

    /// Microseconds since 1970, from the timeval at the front.
    pub fn start(entry: &[u8]) -> u64 {
        let seconds = u64::from_ne_bytes(entry[..8].try_into().expect("eight bytes"));
        seconds
            .wrapping_mul(1_000_000)
            .wrapping_add(u32(entry, 8).into())
    }
}

/// The kind of each core. Only the device tree tells: `hw.perflevel` lists the kinds in
/// another order than the cores. Empty when they are all alike.
async fn classes() -> HashMap<u16, CoreClass> {
    let command = tokio::process::Command::new("/usr/sbin/ioreg")
        .args(["-p", "IODeviceTree", "-r", "-n", "cpus", "-l", "-w", "0"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(10), command).await else {
        return HashMap::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut classes = HashMap::new();
    for cpu in text.split("+-o cpu").skip(1) {
        let property = |name: &str| {
            let line = cpu.lines().find(|line| line.contains(name))?;
            Some(line.split_once(" = ")?.1.trim_matches(['<', '>', '"', ' ']))
        };
        let index = property("\"logical-cpu-id\"").and_then(|id| id.parse().ok());
        if let (Some(index), Some(letter)) = (index, property("\"cluster-type\"")) {
            classes.insert(index, wire::class(letter));
        }
    }
    let first = classes.values().next().copied();
    if classes.values().all(|class| Some(*class) == first) {
        classes.clear();
    }
    classes
}

fn number(name: &std::ffi::CStr) -> u64 {
    let mut value = [0u8; 8];
    let size = sysctl(name, &mut value);
    match size {
        4 => u32::from_ne_bytes(value[..4].try_into().expect("four bytes")).into(),
        8 => u64::from_ne_bytes(value),
        _ => 0,
    }
}

fn brand() -> String {
    let mut text = [0u8; 256];
    let size = sysctl(c"machdep.cpu.brand_string", &mut text);
    let text = text[..size].split(|b| *b == 0).next().unwrap_or_default();
    wire::printable(&String::from_utf8_lossy(text))
}

/// How many bytes of `out` it filled; 0 when there is no such value.
fn sysctl(name: &std::ffi::CStr, out: &mut [u8]) -> usize {
    let mut size = out.len();
    // SAFETY: writes at most `size` bytes to `out`.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            out.as_mut_ptr().cast(),
            &mut size,
            null::<libc::c_void>().cast_mut(),
            0,
        )
    };
    if result == 0 { size } else { 0 }
}

fn mach_error(call: &str, code: i32) -> io::Error {
    io::Error::other(format!("{call} failed with {code}"))
}
