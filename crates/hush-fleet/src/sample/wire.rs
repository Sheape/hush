//! Reads what `assets/probe.sh` prints. The format is described at its top.

use super::{
    SampleError,
    tracker::{Born, CoreTime, Placed, Tick, Used},
};
use hush_core::fleet::{Core, CoreClass, CoreSet, MachineInfo, Os};

/// A first sample is about 60 bytes per process, a later one far less.
const MAX_SAMPLE: usize = 16 << 20;

/// Prints the one thing the probe leaves out, as a record it has no letter for.
pub const CPU_MODEL: &str = "{ sed -n 's/^model name[^:]*: *//p' /proc/cpuinfo || \
    /usr/sbin/sysctl -n machdep.cpu.brand_string; } </dev/null 2>/dev/null | sed -n '1s/^/M /p'\n";

pub struct Wire {
    buffer: Vec<u8>,
    /// Bytes since the last complete sample.
    size: usize,
    pub info: MachineInfo,
    pub tick: Tick,
    /// `C` records since the last complete sample. All of them come again when one changes.
    cores: Vec<Core>,
    times: Vec<CoreTime>,
    first: bool,
    greeted: bool,
    open: Option<u64>,
}

impl Wire {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            size: 0,
            info: MachineInfo {
                hostname: String::new(),
                os: Os::Linux,
                arch: String::new(),
                cpu_model: String::new(),
                cores: Vec::new(),
                memory_bytes: 0,
            },
            tick: Tick::default(),
            cores: Vec::new(),
            times: Vec::new(),
            first: true,
            greeted: false,
            open: None,
        }
    }

    /// Expect a new probe, which starts over with everything it knows.
    pub fn restart(&mut self) {
        self.buffer.clear();
        self.size = 0;
        self.cores.clear();
        self.first = true;
        self.greeted = false;
        self.open = None;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.size += bytes.len();
        self.buffer.extend_from_slice(bytes);
    }

    /// True when `tick` and `info` hold the next complete sample.
    pub fn advance(&mut self) -> Result<bool, SampleError> {
        let buffer = std::mem::take(&mut self.buffer);
        let mut rest = &buffer[..];
        let mut done = Ok(false);
        while let (Ok(false), Some(end)) = (&done, rest.iter().position(|b| *b == b'\n')) {
            done = self.line(&String::from_utf8_lossy(&rest[..end]));
            rest = &rest[end + 1..];
        }
        let left = rest.len();
        self.buffer = buffer;
        self.buffer.drain(..self.buffer.len() - left);
        if let Ok(true) = done {
            self.size = left;
        }
        if self.size > MAX_SAMPLE {
            return Err(SampleError::Garbled);
        }
        done
    }

    /// Lines that make no sense are skipped, as are records from newer probes.
    fn line(&mut self, line: &str) -> Result<bool, SampleError> {
        let (letter, rest) = line.split_once(' ').unwrap_or((line, ""));
        let fields: Vec<&str> = rest.split(' ').collect();
        match letter {
            "!" => return self.warning(&fields).map(|()| false),
            "M" => self.info.cpu_model = printable(rest.trim()),
            "H" => self.greeted |= self.hello(&fields).is_some(),
            "C" => self.cores.extend(core(&fields)),
            "S" => self.open(&fields),
            "E" => return Ok(self.close(&fields)),
            _ if self.open.is_none() => {}
            "c" => self.times.extend(core_time(&fields)),
            "m" => self.memory(&fields),
            "l" => self.tick.load1 = load(&fields),
            "N" => self.tick.born.extend(born(&fields)),
            "X" => self.tick.gone.extend(number::<u32>(&fields, 0)),
            "p" => {
                self.used(&fields);
            }
            _ => {}
        }
        Ok(false)
    }

    fn warning(&self, fields: &[&str]) -> Result<(), SampleError> {
        match (fields[0], fields.get(1)) {
            ("20", _) => Err(SampleError::Unsupported(
                "it runs neither Linux nor macOS".into(),
            )),
            ("21", Some(tool)) => Err(SampleError::Unsupported(format!(
                "`{}` is not installed there",
                printable(tool)
            ))),
            ("22", _) => Err(SampleError::Garbled),
            _ => Ok(()),
        }
    }

    fn hello(&mut self, fields: &[&str]) -> Option<()> {
        let &["1", os, _, hz, _, arch, _, boot, node, ..] = fields else {
            return None;
        };
        self.info.os = match os {
            "linux" => Os::Linux,
            "darwin" => Os::MacOs,
            _ => return None,
        };
        self.tick.hz = hz.parse::<u32>().ok().filter(|hz| *hz > 0)?.into();
        self.tick.boot = boot.to_string();
        self.info.arch = decode(arch);
        self.info.hostname = decode(node);
        Some(())
    }

    fn open(&mut self, fields: &[&str]) {
        self.open = number(fields, 0);
        self.times.clear();
        self.tick.clear();
        self.tick.whole = self.first;
        self.tick.uptime = number::<u64>(fields, 1).unwrap_or(0) as f64 / 100.0;
    }

    fn close(&mut self, fields: &[&str]) -> bool {
        let open = self.open.take();
        if !self.greeted || open.is_none() || open != number(fields, 0) {
            return false;
        }
        self.first = false;
        if !self.cores.is_empty() {
            self.info.cores = std::mem::take(&mut self.cores);
            self.info.cores.sort_unstable_by_key(|core| core.index);
            self.info.cores.dedup_by_key(|core| core.index);
        }
        self.info.memory_bytes = self.tick.memory_total;
        let time = |core: &Core| {
            let known = self.times.iter().find(|time| time.index == core.index);
            known.copied().unwrap_or(CoreTime {
                index: core.index,
                busy: 0,
                idle: 0,
            })
        };
        self.tick.cores.extend(self.info.cores.iter().map(time));
        true
    }

    fn memory(&mut self, fields: &[&str]) {
        let kib = |name: &str| {
            let value = fields.iter().find_map(|f| f.strip_prefix(name))?;
            value.parse::<f64>().ok().filter(|v| v.is_finite())
        };
        let total = kib("total=").unwrap_or(0.0);
        let available = kib("avail=").unwrap_or(total).clamp(0.0, total.max(0.0));
        self.tick.memory_total = (total * 1024.0) as u64;
        self.tick.memory_used = ((total - available) * 1024.0) as u64;
    }

    fn used(&mut self, fields: &[&str]) -> Option<()> {
        let pid = number(fields, 0)?;
        self.tick.used.push(Used {
            pid,
            own: number(fields, 1)?,
            children: number(fields, 2)?,
            memory: number::<u64>(fields, 3).unwrap_or(0).saturating_mul(1024),
        });
        for part in fields.get(4)?.split(',') {
            // A Mac says P or E here, which is no core.
            let (core, time) = part.split_once(':')?;
            if let (Ok(core), Ok(time)) = (core.parse(), time.parse()) {
                self.tick.placed.push(Placed { pid, core, time });
            }
        }
        Some(())
    }
}

fn number<T: std::str::FromStr>(fields: &[&str], at: usize) -> Option<T> {
    fields.get(at)?.parse().ok()
}

/// `None` for a core that is switched off.
fn core(fields: &[&str]) -> Option<Core> {
    let index = number(fields, 0)?;
    if fields.get(1) != Some(&"1") {
        return None;
    }
    let siblings = fields.get(3).and_then(|s| s.parse::<CoreSet>().ok());
    Some(Core {
        index,
        physical: siblings.and_then(|s| s.iter().next()).unwrap_or(index),
        class: class(fields.get(2).copied().unwrap_or("-")),
    })
}

pub fn class(letter: &str) -> CoreClass {
    match letter {
        "P" => CoreClass::Performance,
        "E" => CoreClass::Efficiency,
        "L" => CoreClass::LowPower,
        _ => CoreClass::Uniform,
    }
}

fn core_time(fields: &[&str]) -> Option<CoreTime> {
    let field = |at| number::<u64>(fields, at).unwrap_or(0);
    let sum = |at: &[usize]| {
        at.iter()
            .fold(0u64, |sum, at| sum.saturating_add(field(*at)))
    };
    Some(CoreTime {
        index: number(fields, 0)?,
        busy: sum(&[1, 2, 3, 6, 7, 8]),
        idle: sum(&[4, 5]),
    })
}

fn load(fields: &[&str]) -> f32 {
    let one = number::<f32>(fields, 0).filter(|load| load.is_finite());
    one.unwrap_or(0.0).max(0.0)
}

fn born(fields: &[&str]) -> Option<Born> {
    Some(Born {
        pid: number(fields, 0)?,
        ppid: number(fields, 1)?,
        start: number(fields, 2)?,
        tag: fields
            .get(4)
            .filter(|tag| **tag != "-")
            .map(|tag| (*tag).into()),
    })
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail.get(..2).filter(|_| *first == b'%');
        let code = hex
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    printable(&String::from_utf8_lossy(&bytes))
}

/// Without line breaks and terminal escapes, for showing to people.
pub fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}
