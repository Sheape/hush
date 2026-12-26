//! A made-up machine with its own home folder, reached directly or through a fake ssh.
#![allow(dead_code)]

#[path = "../../../hush-fleet/tests/support/fake_ssh.rs"]
pub mod fake_ssh;

use fake_ssh::script_file;
use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_fleet::ssh::Host;
use hush_protocol::sync::{Change, MachinePlan, Outcome, Subject};
use hush_sync::{Prepared, Source, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct Lab {
    pub home: PathBuf,
    /// hush's own configuration folder, outside the machine.
    pub config: PathBuf,
    pub target: Target,
    pub running: BTreeSet<HarnessKind>,
    // Kept for their folders.
    _temp: tempfile::TempDir,
    _machine: Option<fake_ssh::Machine>,
}

/// Where a harness's servers are, and an example of the file.
pub const CONFIGS: [(HarnessKind, &str, &str); 7] = [
    (
        HarnessKind::ClaudeCode,
        ".claude.json",
        include_str!("../fixtures/claude.json"),
    ),
    (
        HarnessKind::Codex,
        ".codex/config.toml",
        include_str!("../fixtures/codex.toml"),
    ),
    (
        HarnessKind::Antigravity,
        ".gemini/config/mcp_config.json",
        include_str!("../fixtures/antigravity.json"),
    ),
    (
        HarnessKind::Freehand,
        ".freehand/config.json",
        include_str!("../fixtures/freehand.json"),
    ),
    (
        HarnessKind::OpenCode,
        ".config/opencode/opencode.jsonc",
        include_str!("../fixtures/opencode.jsonc"),
    ),
    (
        HarnessKind::Pi,
        ".pi/agent/mcp.json",
        include_str!("../fixtures/pi.json"),
    ),
    (
        HarnessKind::DeepSeek,
        ".dsh/cordis.patch.yml",
        include_str!("../fixtures/dsh.yml"),
    ),
];

/// Variables that move a harness's files.
pub const MOVERS: [&str; 7] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "FREEHAND_HOME",
    "OPENCODE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "PI_CODING_AGENT_DIR",
    "DSH_HOME",
];

/// `claude mcp` as far as hush uses it, on the same file.
const CLAUDE: &str = r#"#!/usr/bin/env python3
import json, os, sys
home = os.environ.get("CLAUDE_CONFIG_DIR") or os.environ["HOME"]
path, args = os.path.join(home, ".claude.json"), sys.argv[1:]
if args == ["--version"]:
    print("2.1.300 (Claude Code)"); sys.exit()
state = json.load(open(path)) if os.path.exists(path) else {}
servers = state.setdefault("mcpServers", {})
assert args[0] == "mcp" and args[2:4] == ["--scope", "user"], args
if args[1] == "remove":
    if args[4] not in servers: sys.exit("No MCP server found")
    del servers[args[4]]
elif args[1] == "add-json":
    if args[4] in servers: sys.exit("MCP server already exists")
    servers[args[4]] = json.loads(args[5])
json.dump(state, open(path + ".new", "w"), indent=2)
os.rename(path + ".new", path)
"#;

impl Lab {
    pub fn local() -> Self {
        fake_ssh::seal();
        let temp = tempfile::tempdir().unwrap();
        // As harnesses and shells see it, /var is /private/var on macOS.
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        let env = [
            ("HOME", home.display().to_string()),
            ("PATH", format!("{}/first:/usr/bin:/bin", home.display())),
        ];
        let env = env.into_iter().map(|(k, v)| (k.to_string(), v));
        Self {
            target: Target::Local(env.collect()),
            config: root.join("config"),
            home,
            running: BTreeSet::new(),
            _temp: temp,
            _machine: None,
        }
    }

    pub fn ssh() -> Self {
        let machine = fake_ssh::Machine::new();
        let temp = tempfile::tempdir().unwrap();
        fs::write(machine.home.join(".profile"), "").unwrap();
        machine.greet("Welcome to the machine!\n");
        Self {
            target: Target::Ssh(Host::new(&machine.name, None).unwrap()),
            config: temp.path().join("config"),
            home: machine.home.clone(),
            running: BTreeSet::new(),
            _temp: temp,
            _machine: Some(machine),
        }
    }

    /// Put a program on the machine that says it is this version.
    pub fn harness(&self, kind: HarnessKind) {
        let script = match kind {
            HarnessKind::ClaudeCode => CLAUDE.to_string(),
            HarnessKind::OpenCode => "#!/bin/sh\necho opencode v2.6.7\n".into(),
            kind => format!("#!/bin/sh\necho {} 1.0.0\n", kind.binary()),
        };
        self.program(kind.binary(), &script);
    }

    pub fn program(&self, name: &str, script: &str) {
        script_file(&self.home.join("first").join(name), script);
    }

    pub fn set_env(&mut self, name: &str, value: &str) {
        match &mut self.target {
            Target::Local(env) => drop(env.insert(name.into(), value.into())),
            Target::Ssh(_) => {
                let profile = self.home.join(".profile");
                let text = fs::read_to_string(&profile).unwrap();
                fs::write(profile, format!("{text}{name}='{value}'; export {name}\n")).unwrap();
            }
        }
    }

    pub fn write(&self, path: &str, text: &str) {
        put(&self.home.join(path), text);
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.home.join(path)).unwrap()
    }

    pub fn exists(&self, path: &str) -> bool {
        self.home.join(path).symlink_metadata().is_ok()
    }

    pub fn manifest(&self, text: &str) {
        put(
            &self.config.join("fleet.toml"),
            &format!("version = 1\n{text}"),
        );
    }

    pub fn skill(&self, name: &str, text: &str) {
        put(
            &self.config.join("skills").join(name).join("SKILL.md"),
            text,
        );
    }

    /// Fails the test before hush looks at anything outside of the made-up machine.
    pub fn assert_sealed(&self) {
        let env = match (&self.target, &self._machine) {
            (Target::Local(env), _) => env.clone(),
            (Target::Ssh(_), Some(machine)) => {
                let mut ssh = std::process::Command::new("ssh");
                // By way of the login shell, as hush does it.
                ssh.args(["--", &machine.name, "\"$SHELL\" -lic env"]);
                let out = ssh.stdin(std::process::Stdio::null()).output().unwrap();
                let out = String::from_utf8_lossy(&out.stdout).into_owned();
                let pairs = out.lines().filter_map(|l| l.split_once('='));
                pairs.map(|(k, v)| (k.into(), v.into())).collect()
            }
            _ => unreachable!("an ssh lab has a machine"),
        };
        assert_eq!(Path::new(&env["HOME"]), self.home);
        for name in MOVERS {
            let inside = env
                .get(name)
                .is_none_or(|v| Path::new(v).starts_with(&self.home));
            assert!(inside, "{name} leads out of the lab");
        }
        // Programs from elsewhere are real: an installer among them would really install.
        for dir in std::env::split_paths(&env["PATH"]) {
            let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
            let system = system.iter().any(|s| dir == Path::new(s));
            let inside = system || dir.starts_with(&self.home);
            assert!(inside, "{} on PATH is out of the lab", dir.display());
        }
    }

    /// The same for what a plan would write.
    pub fn assert_inside(&self, prepared: &Prepared) {
        for change in &prepared.plan.changes {
            if matches!(change.subject, Subject::Harness | Subject::Tool) {
                continue; // The target is a command.
            }
            let target = Path::new(&change.target);
            let inside = target.starts_with("~") || target.starts_with(&self.home);
            assert!(inside, "{} leads out of the lab", change.target);
        }
    }

    pub async fn plan(&self) -> Prepared {
        self.plan_from(&Source::load(&self.config).unwrap()).await
    }

    pub async fn plan_from(&self, source: &Source) -> Prepared {
        self.assert_sealed();
        let prepared = self.unguarded_plan_from(source).await;
        self.assert_inside(&prepared);
        let settled = settled(&prepared.plan);
        for item in changing(&prepared.plan.changes) {
            assert!(!settled.contains(&item), "{item:?} is in both lists");
        }
        prepared
    }

    /// Only for the test of the guards. Reads, and never writes.
    pub async fn unguarded_plan(&self) -> Prepared {
        let source = Source::load(&self.config).unwrap();
        self.unguarded_plan_from(&source).await
    }

    async fn unguarded_plan_from(&self, source: &Source) -> Prepared {
        let id = MachineId::new();
        let prepared = hush_sync::plan(source, id, "lab", &self.target, &self.running).await;
        assert_eq!(prepared.plan.error, None);
        prepared
    }

    /// Plan and apply, overwriting where hush asks if `overwrite` is set.
    pub async fn sync(&self, overwrite: bool) -> Vec<Outcome> {
        let prepared = self.plan().await;
        self.apply(prepared, overwrite).await
    }

    pub async fn import(&self) -> hush_sync::Import {
        self.assert_sealed();
        hush_sync::import(&self.target, "lab").await.unwrap()
    }

    pub async fn apply(&self, prepared: Prepared, overwrite: bool) -> Vec<Outcome> {
        self.assert_sealed();
        self.assert_inside(&prepared);
        let ids = prepared.plan.changes.iter().map(|c| c.id.clone());
        let picked = ids.filter(|_| overwrite).collect();
        hush_sync::apply(prepared, &self.target, &picked, &self.running, |_, _| {}).await
    }

    pub async fn changes(&self) -> Vec<Change> {
        self.plan().await.plan.changes
    }

    /// Every path below the home folder, links as links.
    pub fn snapshot(&self) -> BTreeMap<PathBuf, Seen> {
        self.snapshot_of(&self.home)
    }

    pub fn snapshot_of(&self, dir: &Path) -> BTreeMap<PathBuf, Seen> {
        let mut all = BTreeMap::new();
        walk(dir, &mut all);
        all
    }

    /// The same without hush's own records, and without times.
    pub fn content(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let state = self.home.join(".local/state");
        let all = self.snapshot().into_iter();
        all.filter(|(path, seen)| !path.starts_with(&state) && seen.kind != 'd')
            .map(|(path, seen)| (path, seen.bytes))
            .collect()
    }
}

/// What a change is about.
pub type About = (Option<HarnessKind>, Subject, String);

pub fn changing<'a>(changes: impl IntoIterator<Item = &'a Change>) -> Vec<About> {
    let changes = changes.into_iter();
    changes
        .map(|c| (c.harness, c.subject, c.name.clone()))
        .collect()
}

pub fn settled(plan: &MachinePlan) -> Vec<About> {
    let settled = plan.settled.iter();
    settled
        .map(|s| (s.harness, s.subject, s.name.clone()))
        .collect()
}

pub fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub kind: char,
    pub bytes: Vec<u8>,
    pub mode: u32,
    pub time: SystemTime,
}

fn walk(dir: &Path, all: &mut BTreeMap<PathBuf, Seen>) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.join("Caches/com.apple.python").exists() {
            // Apple's python3, which runs the fake `claude`, keeps a cache in ~/Library.
            continue;
        }
        let meta = path.symlink_metadata().unwrap();
        let (kind, bytes) = if meta.is_symlink() {
            (
                'l',
                fs::read_link(&path)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes(),
            )
        } else if meta.is_dir() {
            walk(&path, all);
            ('d', vec![])
        } else {
            ('f', fs::read(&path).unwrap())
        };
        let (mode, time) = (meta.permissions().mode() & 0o7777, meta.modified().unwrap());
        all.insert(
            path,
            Seen {
                kind,
                bytes,
                mode,
                time,
            },
        );
    }
}

/// Paths that differ. The contents may be long, so they are not printed.
pub fn differing(a: &BTreeMap<PathBuf, Seen>, b: &BTreeMap<PathBuf, Seen>) -> Vec<PathBuf> {
    let paths: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    let paths = paths.into_iter().filter(|p| a.get(*p) != b.get(*p));
    paths.cloned().collect()
}

pub fn errors(outcomes: &[Outcome]) -> Vec<String> {
    let errors = outcomes.iter();
    errors
        .filter_map(|o| Some(format!("{}: {}", o.change.id, o.error.as_ref()?)))
        .collect()
}

/// Compare with a checked in file. `UPDATE=1 cargo test` rewrites it.
pub fn expect(name: &str, found: &str) {
    let path = format!("{}/tests/expected/{name}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE").is_some() {
        put(path.as_ref(), found);
    }
    pretty(&fs::read_to_string(path).unwrap_or_default(), found);
}

pub fn pretty(expected: &str, found: &str) {
    assert!(expected == found, "expected:\n{expected}\nfound:\n{found}");
}
