use super::Scope;
use crate::ssh::runtime_dir;
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Once,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Debug)]
pub struct Jobserver {
    path: PathBuf,
    fifo: File,
    slots: usize,
    collecting: Arc<AtomicUsize>,
}

impl Jobserver {
    pub fn new(scope: &Scope, slots: usize) -> io::Result<Self> {
        static SWEPT: Once = Once::new();
        let dir = runtime_dir()?;
        SWEPT.call_once(|| sweep(&dir));
        let path = dir.join(format!("{scope}.jobs"));
        let name = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: `name` is a valid C string that outlives the call.
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let fifo = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)?;
        let mut server = Self {
            path,
            fifo,
            slots: 1,
            collecting: Arc::default(),
        };
        server.resize(slots)?;
        Ok(server)
    }

    pub fn slots(&self) -> usize {
        self.slots
    }

    pub fn resize(&mut self, slots: usize) -> io::Result<()> {
        let slots = slots.max(1);
        self.add(slots.saturating_sub(self.slots))?;
        for _ in slots..self.slots {
            self.collect_one()?;
        }
        self.slots = slots;
        Ok(())
    }

    pub fn refill(&mut self) -> io::Result<()> {
        self.add(self.collecting.load(Ordering::Acquire))?;
        for _ in 0..1000 {
            if self.collecting.load(Ordering::Acquire) == 0 {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        while matches!((&self.fifo).read(&mut [0; 64]), Ok(1..)) {}
        self.add(self.slots - 1)
    }

    fn add(&self, slots: usize) -> io::Result<()> {
        (&self.fifo).write_all(&vec![b'+'; slots])
    }

    fn collect_one(&self) -> io::Result<()> {
        let mut fifo = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.path)?;
        let place = |file: &File| file.metadata().map(|m| (m.dev(), m.ino()));
        if place(&fifo)? != place(&self.fifo)? {
            return Err(io::Error::other("something else is in its place"));
        }
        // SAFETY: `fifo` is an open file, and no other flag that can be changed is set.
        if unsafe { libc::fcntl(fifo.as_raw_fd(), libc::F_SETFL, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let collecting = self.collecting.clone();
        collecting.fetch_add(1, Ordering::AcqRel);
        thread::Builder::new()
            .name("jobserver".into())
            .spawn(move || {
                let _ = fifo.read_exact(&mut [0]);
                collecting.fetch_sub(1, Ordering::AcqRel);
            })?;
        Ok(())
    }

    fn makeflags(&self) -> String {
        format!(
            "-j{} --jobserver-auth=fifo:{}",
            self.slots,
            self.path.display()
        )
    }
}

impl Drop for Jobserver {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn sweep(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let age = entry.metadata().and_then(|m| m.modified());
        let old = age.is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(60)));
        if !old || path.extension() != Some(OsStr::new("jobs")) {
            continue;
        }
        let mut open = OpenOptions::new();
        open.write(true).custom_flags(libc::O_NONBLOCK);
        if open.open(&path).err().and_then(|e| e.raw_os_error()) == Some(libc::ENXIO) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn build_env(jobs: usize, jobserver: Option<&Jobserver>) -> Vec<(String, String)> {
    let jobs = jobs.max(1).to_string();
    let mut env = vec![("CARGO_BUILD_JOBS", jobs.clone())];
    match jobserver {
        Some(server) => env.push(("MAKEFLAGS", server.makeflags())),
        None => env.push(("CMAKE_BUILD_PARALLEL_LEVEL", jobs.clone())),
    }
    env.push(("OMP_NUM_THREADS", jobs));
    env.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

pub async fn make_reads_fifo(path: &OsStr) -> bool {
    let found = std::env::split_paths(path)
        .map(|dir| dir.join("make"))
        .find(|p| p.is_file());
    let Some(make) = found else { return true };
    if cfg!(target_os = "macos") && make == Path::new("/usr/bin/make") {
        return false;
    }
    let mut version = tokio::process::Command::new(make);
    version
        .arg("--version")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), version.output()).await;
    let Ok(Ok(out)) = out else { return false };
    let text = String::from_utf8_lossy(&out.stdout);
    let number = text
        .strip_prefix("GNU Make ")
        .and_then(|t| t.split_whitespace().next());
    let mut parts = number
        .unwrap_or("0")
        .split('.')
        .map(|p| p.parse().unwrap_or(0));
    let version: (u32, u32) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    version >= (4, 4)
}
