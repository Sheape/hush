//! Random manifests, machines and edits by the user.

mod support;

use hush_core::harness::HarnessKind;
use hush_protocol::sync::{Action, MachinePlan, Subject};
use proptest::{prelude::*, test_runner::FileFailurePersistence};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use support::{CONFIGS, Lab, changing, differing, errors, put, settled};

/// Servers by name, each in several versions. `files` is also the name of a server that
/// the user set up in every fixture, in the first version even with the same content.
const SERVERS: [(&str, [&str; 4]); 4] = [
    (
        "files",
        [
            "command = \"npx\"\nargs = [\"-y\", \"files-mcp\"]",
            "command = \"npx\"\nargs = [\"-y\", \"files-mcp\"]\nenv = { ROOT = \"/srv/files\" }",
            "command = \"/opt/files\"",
            "url = \"https://files.example.org/mcp\"",
        ],
    ),
    (
        "tracker",
        [
            "command = \"npx\"\nargs = [\"tracker-mcp\"]\nenv = { TOKEN = { secret = \"TOKEN\" } }",
            "command = \"npx\"\nargs = [\"tracker-mcp\", \"--quote=\\\"'\\\\\"]",
            "url = \"https://tracker.example.org\"\nheaders = { Authorization = { bearer = \"TOKEN\" } }",
            "command = \"tracker\"\nenv = { A = \"é\\n#\", B = \"\" }",
        ],
    ),
    (
        "web",
        [
            "url = \"https://web.example.org\"",
            "url = \"https://web.example.org\"\nheaders = { X-A = \"1\", X-B = { secret = \"B\" } }",
            "url = \"https://web.example.org\"\nheaders = { X-A = \"2\" }",
            "command = \"web\"",
        ],
    ),
    (
        "dot.ted",
        [
            "command = \"a\"",
            "command = \"b\"",
            "command = \"c\"",
            "url = \"http://localhost:1/\"",
        ],
    ),
];

const NAMES: [&str; 7] = [
    "claude", "codex", "agy", "freehand", "opencode", "pi", "dsh",
];

/// Which version of each thing the manifest has, if any, and for which harnesses.
#[derive(Debug, Clone)]
struct Fleet {
    servers: [Option<(usize, u8)>; 4],
    skills: [Option<usize>; 3],
    instructions: Option<(usize, u8)>,
}

const EMPTY: Fleet = Fleet {
    servers: [None; 4],
    skills: [None; 3],
    instructions: None,
};

fn fleet() -> impl Strategy<Value = Fleet> {
    let server = prop::option::weighted(0.7, (0..4usize, 1..128u8));
    let skill = prop::option::weighted(0.6, 0..3usize);
    let servers = prop::array::uniform4(server);
    let skills = prop::array::uniform3(skill);
    let instructions = prop::option::of((0..3usize, 1..128u8));
    (servers, skills, instructions).prop_map(|(servers, skills, instructions)| Fleet {
        servers,
        skills,
        instructions,
    })
}

fn harnesses(mask: u8) -> String {
    let names = NAMES.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
    let names: Vec<_> = names.map(|(_, n)| format!("\"{n}\"")).collect();
    format!("harnesses = [{}]\n", names.join(", "))
}

const SKILLS: [&str; 3] = ["one", "two", "three"];

impl Fleet {
    /// What this wants on the machine and the plan says nothing about.
    fn unmentioned(&self, start: &Start, plan: &MachinePlan) -> Vec<String> {
        let mut said = settled(plan);
        said.extend(changing(&plan.changes));
        let noted = |words: &[&str]| {
            let mut notes = plan.notes.iter();
            notes.any(|n| words.iter().all(|w| n.contains(w)))
        };
        let mut missing = vec![];
        for (name, _) in SKILLS.iter().zip(&self.skills).filter(|(_, v)| v.is_some()) {
            if !said.contains(&(None, Subject::Skill, name.to_string())) {
                missing.push(format!("skill {name}"));
            }
        }
        for (i, (kind, ..)) in CONFIGS.into_iter().enumerate() {
            let here = start.harnesses >> i & 1 == 1;
            let label = kind.label();
            let absent = noted(&[label, "not installed"]) || noted(&["No harness"]);
            for ((name, _), wanted) in SERVERS.iter().zip(&self.servers) {
                let aimed = wanted.is_some_and(|(_, mask)| mask >> i & 1 == 1);
                let item = (Some(kind), Subject::McpServer, name.to_string());
                let quoted = format!("`{name}`");
                let explained = match here {
                    true => noted(&[label, &quoted]) || noted(&[&quoted, "cannot be changed"]),
                    false => absent,
                };
                if aimed && !said.contains(&item) && !explained {
                    missing.push(format!("{label}: server {name}"));
                }
            }
            let aimed = self.instructions.is_some_and(|(_, m)| m >> i & 1 == 1);
            let item = (Some(kind), Subject::Instructions, "Instructions".into());
            let explained = match here {
                true => noted(&[label, "instructions"]),
                false => absent,
            };
            if aimed && !said.contains(&item) && !explained {
                missing.push(format!("{label}: instructions"));
            }
        }
        missing
    }

    fn write(&self, lab: &Lab) {
        let mut text = String::new();
        for ((name, versions), wanted) in SERVERS.iter().zip(&self.servers) {
            if let Some((version, mask)) = wanted {
                let mask = harnesses(*mask);
                text += &format!("[mcp.\"{name}\"]\n{}\n{mask}", versions[*version]);
            }
        }
        if let Some((version, mask)) = &self.instructions {
            text += &format!("[instructions]\nfile = \"all.md\"\n{}", harnesses(*mask));
            let texts = [
                "Be brief.",
                "Be kind.\n\n- Always.\n",
                "# <!-- hush -->\n@x\n",
            ];
            put(&lab.config.join("all.md"), texts[*version]);
        }
        let _ = fs::remove_dir_all(lab.config.join("skills"));
        fs::create_dir_all(lab.config.join("skills")).unwrap();
        for (name, version) in SKILLS.iter().zip(&self.skills) {
            if let Some(version) = version {
                let dir = lab.config.join("skills").join(name);
                put(
                    &dir.join("SKILL.md"),
                    &format!("# {name}\nversion {version}\n"),
                );
                // Files come and go between versions.
                put(&dir.join(format!("scripts/v{version}.sh")), "#!/bin/sh\n");
            }
        }
        lab.manifest(&format!("[skills]\ninclude = [\"*\"]\n{text}"));
    }
}

/// Something the user or another program does to the machine.
#[derive(Debug, Clone)]
enum Edit {
    /// In every configuration file.
    Replace(&'static str, &'static str),
    AppendComment(usize),
    AppendRules(&'static str),
    ChangeSkill(&'static str),
    Remove(&'static str),
}

fn edit() -> impl Strategy<Value = Edit> {
    let replace = prop::sample::select(vec![
        ("tracker-mcp", "my-tracker"),
        ("web.example.org", "web.example.net"),
        ("files-mcp", "files-mcp@2"),
        ("Be brief.", "Be verbose."),
        ("Bearer", "bearer"),
    ]);
    let remove = prop::sample::select(vec![
        ".agents/skills/one",
        ".agents/skills",
        ".claude/skills/one",
        ".claude/skills/two",
        ".freehand/skills",
        ".codex/AGENTS.md",
        ".pi/agent/mcp.json",
        ".local/state/hush",
        ".local/state/hush/applied.json",
        ".agents/skills/two/.hush",
    ]);
    prop_oneof![
        3 => replace.prop_map(|(a, b)| Edit::Replace(a, b)),
        1 => (1..3usize).prop_map(Edit::AppendComment),
        1 => prop::sample::select(vec!["mine\n", "no newline"]).prop_map(Edit::AppendRules),
        1 => prop::sample::select(vec!["one", "two"]).prop_map(Edit::ChangeSkill),
        3 => remove.prop_map(Edit::Remove),
    ]
}

impl Edit {
    fn make(&self, lab: &Lab) {
        let append = |path: &str, text: &str| {
            if lab.exists(path) {
                lab.write(path, &(lab.read(path) + text));
            }
        };
        match self {
            Self::Replace(from, to) => {
                let files = CONFIGS.iter().map(|c| c.1).chain(RULES);
                for path in files.filter(|p| lab.exists(p)) {
                    lab.write(path, &lab.read(path).replace(from, to));
                }
            }
            Self::AppendComment(n) => {
                append(".codex/config.toml", &format!("# comment {n}\n"));
                append(
                    ".config/opencode/opencode.jsonc",
                    &format!("// comment {n}\n"),
                );
                append(".dsh/cordis.patch.yml", &format!("# comment {n}\n"));
            }
            Self::AppendRules(text) => append(".codex/AGENTS.md", text),
            Self::ChangeSkill(name) => append(&format!(".agents/skills/{name}/SKILL.md"), "more\n"),
            Self::Remove(path) => {
                let path = lab.home.join(path);
                let _ = fs::remove_dir_all(&path);
                let _ = fs::remove_file(&path);
            }
        }
    }
}

const RULES: [&str; 3] = [
    ".codex/AGENTS.md",
    ".claude/CLAUDE.md",
    ".pi/agent/AGENTS.md",
];

/// Which harnesses are there and what their files hold at first.
#[derive(Debug, Clone)]
struct Start {
    harnesses: u8,
    files: [u8; 7],
    rules: [u8; 3],
    /// `~/.claude/skills` is a link to `~/.agents/skills`.
    linked: bool,
}

fn start() -> impl Strategy<Value = Start> {
    let files = prop::array::uniform7(0..4u8);
    // A fake `claude` takes long to start, so it is there less often.
    let harnesses = (0..64u8, prop::bool::weighted(0.3)).prop_map(|(m, c)| m << 1 | u8::from(c));
    (
        harnesses,
        files,
        prop::array::uniform3(0..3u8),
        any::<bool>(),
    )
        .prop_map(|(harnesses, files, rules, linked)| Start {
            harnesses,
            files,
            rules,
            linked,
        })
}

impl Start {
    fn write(&self, lab: &Lab) {
        for (i, (kind, path, text)) in CONFIGS.into_iter().enumerate() {
            if self.harnesses >> i & 1 == 1 {
                lab.harness(kind);
            }
            match self.files[i] {
                0 => {}
                // A file that looks nothing like the harness's own.
                1 if kind == HarnessKind::Codex => lab.write(path, &text.replace('\n', "\r\n")),
                // Claude Code always writes its own file alike.
                1 if !matches!(kind, HarnessKind::DeepSeek | HarnessKind::ClaudeCode) => {
                    lab.write(path, &text.replace("  ", "\t"))
                }
                _ => lab.write(path, text),
            }
        }
        for (path, how) in RULES.iter().zip(self.rules) {
            match how {
                0 => {}
                1 => lab.write(path, include_str!("fixtures/AGENTS.md")),
                // Many people keep one file for all harnesses.
                _ => {
                    lab.write("dotfiles/rules.md", "# shared\n");
                    fs::create_dir_all(lab.home.join(path).parent().unwrap()).unwrap();
                    std::os::unix::fs::symlink(
                        lab.home.join("dotfiles/rules.md"),
                        lab.home.join(path),
                    )
                    .unwrap();
                }
            }
        }
        if self.linked {
            lab.write(".agents/skills/own/SKILL.md", "mine\n");
            fs::create_dir_all(lab.home.join(".claude")).unwrap();
            std::os::unix::fs::symlink("../.agents/skills", lab.home.join(".claude/skills"))
                .unwrap();
        }
    }
}

fn run<F: Future>(work: F) -> F::Output {
    tokio::runtime::Runtime::new().unwrap().block_on(work)
}

/// The fixture's comments and entries that hush has no business with.
fn untouched(lab: &Lab, path: &str, original: &str) -> Vec<String> {
    let now = lab.read(path);
    let mine = |line: &&str| {
        let line = line.trim();
        line.starts_with(['#', '/']) || line.contains("theme")
    };
    let lines = original.lines().filter(mine);
    lines
        .filter(|l| !now.contains(l.trim()))
        .map(|l| format!("{path} lost {l}"))
        .collect()
}

fn check_untouched(lab: &Lab, start: &Start) -> Vec<String> {
    let configs = CONFIGS.iter().enumerate();
    configs
        .filter(|(i, (_, path, _))| start.files[*i] > 0 && lab.exists(path))
        .flat_map(|(_, (_, path, text))| untouched(lab, path, text))
        .collect()
}

/// Settings of the user's in their server `files` that hush knows nothing about.
const OWN: [(&str, &str); 6] = [
    ("\"files\": {", "\"timeout\": 9000"),
    ("[mcp_servers.files]", "startup_timeout_sec = 20.5"),
    ("\"files\": {", "\"disabled\": true"),
    ("\"files\": {", "\"persistent\": true"),
    ("\"files\": {", "\"codemode\": false"),
    ("\"files\": {", "\"directTools\": true"),
];

/// Which files have the user's server, or what is left of it, without their settings.
fn stripped(lab: &Lab) -> [bool; 6] {
    std::array::from_fn(|i| {
        let path = CONFIGS[i].1;
        let text = if lab.exists(path) {
            lab.read(path)
        } else {
            String::new()
        };
        text.contains(OWN[i].0) && !text.contains(OWN[i].1)
    })
}

/// A sequence of manifests, with nobody else touching the machine.
fn alone(lab: Lab, start: &Start, fleets: &[Fleet]) -> Result<(), TestCaseError> {
    start.write(&lab);
    let original = lab.content();
    let nothing: Vec<PathBuf> = vec![];
    // The user's server `files` where it agreed with one manifest and followed the next.
    let mut followed = BTreeSet::new();
    run(async {
        for fleet in fleets.iter().chain([&EMPTY]) {
            fleet.write(&lab);
            let before = lab.snapshot();
            let prepared = lab.plan().await;
            prop_assert_eq!(fleet.unmentioned(start, &prepared.plan), vec![""; 0]);
            prop_assert_eq!(
                differing(&before, &lab.snapshot()),
                nothing.clone(),
                "planning wrote"
            );

            let asked = prepared.plan.changes.iter();
            for change in asked.clone() {
                let changed = change.action == Action::Change && change.conflict.is_none();
                let path = lab.home.join(change.target.trim_start_matches("~/"));
                if changed && change.name == "files" && original.contains_key(&path) {
                    followed.insert(path);
                }
            }
            let asked: Vec<_> = asked
                .filter(|c| c.conflict.is_some())
                .map(|c| c.id.clone())
                .collect();
            prop_assert_eq!(
                errors(&lab.apply(prepared, false).await),
                Vec::<String>::new()
            );

            // Nothing is left to do but what the user was asked and did not answer.
            let left = lab.changes().await;
            for change in &left {
                prop_assert!(asked.contains(&change.id), "still there: {change:#?}");
            }
            let before = lab.snapshot();
            lab.sync(false).await;
            prop_assert_eq!(
                differing(&before, &lab.snapshot()),
                nothing.clone(),
                "written twice"
            );
        }
        // The last manifest was empty, so everything is as it was. A table that hush had
        // to create may remain, but only in files that hush created.
        let now = lab.content();
        prop_assert_eq!(stripped(&lab), [false; 6]);
        prop_assert_eq!(check_untouched(&lab, start), Vec::<String>::new());
        for (path, bytes) in original.iter().filter(|(p, _)| !followed.contains(*p)) {
            let show = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            prop_assert_eq!(show(bytes), show(&now[path]), "{}", path.display());
        }
        for (path, bytes) in now.iter().filter(|(p, _)| !original.contains_key(*p)) {
            let text = String::from_utf8_lossy(bytes);
            let empty = text.replace(char::is_whitespace, "");
            let empty = [
                "",
                "{}",
                "{\"mcpServers\":{}}",
                "{\"mcp_servers\":{}}",
                "{\"mcp\":{\"servers\":{}}}",
            ]
            .contains(&empty.as_str());
            prop_assert!(empty, "{} is left with {text}", path.display());
        }
        Ok(())
    })
}

/// Every case starts hundreds of processes. `PROPTEST_CASES` asks for more of them.
fn cases(few: u32) -> ProptestConfig {
    let asked = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|n| n.parse().ok());
    ProptestConfig {
        cases: asked.unwrap_or(few),
        max_shrink_iters: 40,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..Default::default()
    }
}

proptest! {
    #![proptest_config(cases(16))]

    #[test]
    fn whatever_hush_adds_it_can_take_away(
        start in start(),
        fleets in prop::collection::vec(fleet(), 1..3),
    ) {
        alone(Lab::local(), &start, &fleets)?;
    }

    #[test]
    fn the_manifest_wins_where_the_user_says_so(
        start in start(),
        rounds in prop::collection::vec((fleet(), prop::collection::vec(edit(), 0..4)), 1..4),
    ) {
        let lab = Lab::local();
        start.write(&lab);
        run(async {
            for (fleet, edits) in &rounds {
                fleet.write(&lab);
                let has = |i: usize| lab.exists(CONFIGS[i].1) && lab.read(CONFIGS[i].1).contains(OWN[i].1);
                let had: [bool; 6] = std::array::from_fn(has);
                let done = lab.sync(true).await;
                prop_assert_eq!(errors(&done), Vec::<String>::new());
                let plan = lab.plan().await.plan;
                prop_assert!(plan.changes.is_empty(), "still there: {:#?}", plan.changes);
                let done = done.iter().map(|o| &o.change);
                let settled = settled(&plan);
                for item in changing(done.filter(|c| c.action != Action::Remove)) {
                    prop_assert!(settled.contains(&item), "{item:?} is not settled");
                }
                prop_assert_eq!(fleet.unmentioned(&start, &plan), vec![""; 0]);
                prop_assert_eq!(check_untouched(&lab, &start), Vec::<String>::new());
                // However often the server itself was changed, unless all of it is gone.
                for (i, stripped) in stripped(&lab).into_iter().enumerate() {
                    prop_assert!(!(had[i] && stripped), "{} lost {}", CONFIGS[i].1, OWN[i].1);
                }
                for edit in edits {
                    edit.make(&lab);
                }
            }
            Ok(())
        })?;
    }

    /// The user set a machine up just as the manifest says and looked at the plan. From
    /// then on the manifest may change without a question, except for removals, and what
    /// changes on the machine is still theirs.
    #[test]
    fn what_agreed_once_follows_the_manifest(
        start in start(),
        first in fleet(),
        second in fleet(),
        ssh in prop::bool::weighted(0.1),
        edits in prop::collection::vec(edit(), 0..2),
    ) {
        let lab = if ssh { Lab::ssh() } else { Lab::local() };
        start.write(&lab);
        run(async {
            first.write(&lab);
            prop_assert_eq!(errors(&lab.sync(true).await), Vec::<String>::new());
            // As if hush had never been there.
            let _ = fs::remove_dir_all(lab.home.join(".local/state/hush"));
            for name in SKILLS {
                let _ = fs::remove_file(lab.home.join(format!(".agents/skills/{name}/.hush")));
            }

            let before = lab.content();
            let seen = lab.plan().await;
            prop_assert!(seen.plan.changes.is_empty(), "{:#?}", seen.plan.changes);
            if let Some(agreement) = seen.agreement() {
                agreement.record(&lab.target).await.unwrap();
            }
            prop_assert_eq!(&before, &lab.content(), "more than the record was written");
            prop_assert!(lab.plan().await.agreement().is_none(), "there is more to record");

            second.write(&lab);
            let agreed = settled(&seen.plan);
            let asked = lab.changes().await.into_iter().filter(|c| c.conflict.is_some());
            for change in asked.filter(|c| c.action != Action::Remove) {
                let about = (change.harness, change.subject, change.name.clone());
                prop_assert!(!agreed.contains(&about), "{change:#?}");
            }

            edits.iter().for_each(|e| e.make(&lab));
            let now = lab.content().into_iter();
            let theirs: Vec<_> = now.filter(|(p, b)| before.get(p) != Some(b)).collect();
            lab.sync(false).await;
            for (path, bytes) in &theirs {
                prop_assert!(kept(&lab, path, bytes, &before), "{} was overwritten", path.display());
            }
            Ok(())
        })?;
    }

    /// Without an answer from the user, no edit of theirs is ever undone.
    #[test]
    fn edits_survive_unless_the_user_gives_them_up(
        start in start(),
        first in fleet(),
        second in fleet(),
        early in prop::collection::vec(edit(), 0..3),
        late in prop::collection::vec(edit(), 1..3),
    ) {
        let lab = Lab::local();
        start.write(&lab);
        run(async {
            first.write(&lab);
            lab.sync(true).await;
            let theirs = |before: &BTreeMap<_, Vec<u8>>| {
                let now = lab.content().into_iter();
                now.filter(|(path, bytes)| before.get(path) != Some(bytes)).collect::<Vec<_>>()
            };
            early.iter().for_each(|e| e.make(&lab));
            second.write(&lab);
            let prepared = lab.plan().await;
            // These come after the user has looked at the plan, who then says yes to
            // everything in it.
            let shown = lab.content();
            late.iter().for_each(|e| e.make(&lab));
            let late = theirs(&shown);
            lab.apply(prepared, true).await;
            for (path, bytes) in &late {
                prop_assert!(kept(&lab, path, bytes, &shown), "{} was overwritten", path.display());
            }
            Ok(())
        })?;
    }
}

/// The words the user put into a file are still there.
fn kept(lab: &Lab, path: &Path, bytes: &[u8], before: &BTreeMap<PathBuf, Vec<u8>>) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let old = before
        .get(path)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let now = lab.content();
    let now = now
        .get(path)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let words = [
        "my-tracker",
        "web.example.net",
        "files-mcp@2",
        "Be verbose.",
        "bearer",
        "# comment",
        "// comment",
        "mine",
        "no newline",
        "more",
    ];
    words
        .iter()
        .filter(|w| text.matches(**w).count() > old.matches(**w).count())
        .all(|w| now.matches(*w).count() >= text.matches(*w).count())
}

proptest! {
    #![proptest_config(cases(4))]

    #[test]
    fn whatever_hush_adds_over_ssh_it_can_take_away(
        start in start(),
        fleets in prop::collection::vec(fleet(), 1..3),
    ) {
        alone(Lab::ssh(), &start, &fleets)?;
    }
}
