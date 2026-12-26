//! Machines for tests that need no network: a fake `ssh`, put first on PATH, runs the
//! remote command here with another HOME.
//!
//! Uses nothing but std, so other crates can include it:
//!
//! ```ignore
//! #[path = "../../hush-fleet/tests/support/fake_ssh.rs"]
//! mod fake_ssh;
//! let machine = fake_ssh::Machine::new();
//! let host = hush_fleet::ssh::Host::new(&machine.name, None)?;
//! ```
//!
//! Like the real one it hands the command to a shell as one string, starts it in the home
//! folder, and fails with 255 for hosts it does not know. Unlike the real one, killing it
//! kills the remote shell too.

#![allow(dead_code)]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicU32, Ordering},
    },
};

const SSH: &str = r#"#!/bin/sh
while [ "$1" != -- ]; do shift; done
home=$HUSH_FAKE_SSH/$2; name=$2; shift 2
if [ -f "$home.refuse" ]; then cat "$home.refuse" >&2; exit 255; fi
if ! cd "$home" 2>/dev/null; then
  echo "ssh: Could not resolve hostname $name: Name or service not known" >&2; exit 255
fi
[ ! -f .greeting ] || cat .greeting
# Nothing of the caller's environment: with its XDG_CONFIG_HOME and the like, a test would
# work on the real files of whoever runs it, and with its PATH on the real programs.
exec env -i HOME="$home" SHELL="$HUSH_FAKE_SSH/bin/login-shell" \
  PATH="$home/first:/usr/bin:/bin:/usr/sbin:/sbin" TMPDIR="${TMPDIR:-/tmp}" \
  USER="$USER" LANG="${LANG:-C}" HUSH_FAKE_SSH="$HUSH_FAKE_SSH" sh -c "$*"
"#;

/// The user's shell on such a machine. A real login shell reads /etc/profile, which on macOS
/// puts Homebrew first: an update meant for a fake `npm` once installed a real package.
const LOGIN_SHELL: &str = r#"#!/bin/sh
[ ! -f "$HOME/.profile" ] || . "$HOME/.profile"
while case $1 in -*) ;; *) false ;; esac; do shift; done
eval "$1"
"#;

const SYSTEM: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Variables that lead harnesses to files outside the home folder.
const MOVERS: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "FREEHAND_HOME",
    "OPENCODE_CONFIG_DIR",
    "PI_CODING_AGENT_DIR",
    "DSH_HOME",
];

/// Its home folder goes away when dropped.
pub struct Machine {
    /// The ssh destination.
    pub name: String,
    pub home: PathBuf,
}

impl Machine {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("fake-{}-{count}", std::process::id());
        let home = root().join(&name);
        fs::create_dir_all(&home).unwrap();
        // Resolved, as tests compare it with what `pwd` prints.
        let home = home.canonicalize().unwrap();
        Self { name, home }
    }

    /// From now on ssh prints this and fails, as it does when it cannot connect.
    pub fn refuse(&self, stderr: &str) {
        fs::write(root().join(format!("{}.refuse", self.name)), stderr).unwrap();
    }

    /// Printed on stdout before the command runs, as chatty login files do.
    pub fn greet(&self, text: &str) {
        fs::write(self.home.join(".greeting"), text).unwrap();
    }

    /// Install a script that is found before a system program of that name. Programs from
    /// anywhere else, such as Homebrew's, are never found.
    pub fn install(&self, name: &str, script: &str) {
        script_file(&self.home.join("first").join(name), script);
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
        let _ = fs::remove_file(root().join(format!("{}.refuse", self.name)));
    }
}

pub fn script_file(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Shut this test process off from the real home and from installed programs. Making a
/// machine does it too.
pub fn seal() {
    root();
}

fn root() -> PathBuf {
    static SETUP: Once = Once::new();
    // The target folder can be a link, and what a login shell prints is the real path.
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let root = target.canonicalize().unwrap().join("fake-ssh");
    SETUP.call_once(|| {
        // Every test process writes the same files, so a rename keeps them whole for others.
        let bin = root.join("bin");
        for (name, script) in [("ssh", SSH), ("login-shell", LOGIN_SHELL)] {
            let fresh = bin.join(format!("{name}.{}", std::process::id()));
            script_file(&fresh, script);
            fs::rename(&fresh, bin.join(name)).unwrap();
        }
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        // The machine the tests run on is one of the fleet too, so what they do to it must
        // not reach the files and programs of whoever runs them.
        // SAFETY: std guards its own reads and writes of the environment, and nothing in
        // these tests reads it through C.
        unsafe {
            for (name, _) in std::env::vars_os() {
                let name = name.to_string_lossy().into_owned();
                if name.starts_with("XDG_") || MOVERS.contains(&name.as_str()) {
                    std::env::remove_var(name);
                }
            }
            std::env::set_var("HUSH_FAKE_SSH", &root);
            std::env::set_var("HOME", home);
            std::env::set_var("SHELL", bin.join("login-shell"));
            std::env::set_var("PATH", format!("{}:{SYSTEM}", bin.display()));
        }
    });
    root
}
