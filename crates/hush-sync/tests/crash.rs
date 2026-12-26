//! hush is killed at any moment while it applies a plan.

mod support;

use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_sync::{Source, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use support::{CONFIGS, Lab, errors, put};

fn fleet(lab: &Lab, version: usize) {
    let mut text = String::from("[skills]\ninclude = [\"*\"]\n[instructions]\nfile = \"all.md\"\n");
    for n in 0..3 {
        text += &format!("[mcp.s{n}]\ncommand = \"run\"\nargs = [\"v{version}\"]\n");
        lab.skill(&format!("skill{n}"), &format!("version {version}\n"));
        for file in 0..5 {
            let path = lab.config.join(format!("skills/skill{n}/more/{file}.txt"));
            put(&path, &format!("version {version}\n"));
        }
    }
    put(&lab.config.join("all.md"), &format!("Version {version}.\n"));
    lab.manifest(&text);
}

async fn apply(target: Target, config: &Path) {
    let source = Source::load(config).unwrap();
    let running = BTreeSet::new();
    let prepared = hush_sync::plan(&source, MachineId::new(), "lab", &target, &running).await;
    hush_sync::apply(prepared, &target, &BTreeSet::new(), &running, |_, _| {}).await;
}

/// Not a test: the process that gets killed.
#[test]
#[ignore = "started by the test below"]
fn victim() {
    let Ok(home) = std::env::var("VICTIM_HOME") else {
        return;
    };
    let path = format!("{home}/first:/usr/bin:/bin");
    let env = BTreeMap::from([("HOME".into(), home), ("PATH".into(), path)]);
    let config = std::env::var("VICTIM_CONFIG").unwrap();
    let work = apply(Target::Local(env), config.as_ref());
    tokio::runtime::Runtime::new().unwrap().block_on(work);
}

/// Everything is either the old or the new version, whole.
fn whole(lab: &Lab) {
    for (kind, path, original) in CONFIGS.into_iter().skip(1) {
        let text = lab.read(path);
        let (last, first) = (
            original.trim_end().lines().last().unwrap(),
            original.lines().next().unwrap(),
        );
        assert!(
            text.starts_with(first) && text.contains(last),
            "{path}: {text}"
        );
        if kind == HarnessKind::Pi
            || kind == HarnessKind::Antigravity
            || kind == HarnessKind::Freehand
        {
            serde_json::from_str::<serde_json::Value>(&text).unwrap();
        }
    }
    let skills = lab.home.join(".agents/skills");
    for n in 0..3 {
        let skill = skills.join(format!("skill{n}"));
        if !skill.exists() {
            continue;
        }
        let version = fs::read_to_string(skill.join("SKILL.md")).unwrap();
        for file in 0..5 {
            let text = fs::read_to_string(skill.join(format!("more/{file}.txt"))).unwrap();
            assert_eq!(text, version);
        }
    }
    let state = lab.home.join(".local/state/hush/applied.json");
    if let Ok(text) = fs::read_to_string(state) {
        serde_json::from_str::<serde_json::Value>(&text).unwrap();
    }
}

// Two machines at a time.
#[tokio::test]
async fn nothing_is_ever_half_done() {
    kill_often(1).await;
}

#[tokio::test]
async fn nor_a_moment_later() {
    kill_often(2).await;
}

async fn kill_often(first: u32) {
    let lab = Lab::local();
    for (kind, path, text) in CONFIGS.into_iter().skip(1) {
        lab.harness(kind);
        lab.write(path, text);
    }
    lab.write(".codex/AGENTS.md", "mine\n");
    let victim = || {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["victim", "--exact", "--ignored"])
            .env("VICTIM_HOME", &lab.home)
            .env("VICTIM_CONFIG", &lab.config)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().unwrap()
    };
    // The record says so when the writing begins, and again when it is over.
    let writing = || {
        let state = fs::read_to_string(lab.home.join(".local/state/hush/applied.json"));
        state.is_ok_and(|text| text.contains("\"pending\": \""))
    };
    let wait = |child: &mut Child, wanted: bool| {
        while writing() != wanted && child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    fleet(&lab, 0);
    let mut child = victim();
    wait(&mut child, true);
    let start = Instant::now();
    wait(&mut child, false);
    let full = start.elapsed();
    assert!(child.wait().unwrap().success());
    assert!(lab.changes().await.is_empty());

    let (mut cut_short, mut rounds) = (0, 0);
    for round in (first..=26).step_by(2) {
        fleet(&lab, round as usize);
        let mut child = victim();
        wait(&mut child, true);
        std::thread::sleep(full.mul_f64(f64::from(round * 7 % 26) / 26.0));
        let _ = child.kill();
        child.wait().unwrap();
        whole(&lab);
        // Half a job raises no questions: hush knows its own work.
        let left = lab.plan().await;
        let changes = &left.plan.changes;
        assert!(changes.iter().all(|c| c.conflict.is_none()), "{changes:#?}");
        cut_short += u32::from(!changes.is_empty());
        rounds += 1;
        assert_eq!(errors(&lab.apply(left, false).await), [""; 0]);
        whole(&lab);
        for path in [
            ".agents/skills/skill2/SKILL.md",
            ".codex/config.toml",
            ".dsh/cordis.patch.yml",
            ".codex/AGENTS.md",
        ] {
            assert!(
                lab.read(path).to_lowercase().contains(&format!("{round}")),
                "{path}"
            );
        }
        let names = fs::read_dir(lab.home.join(".agents/skills")).unwrap();
        assert_eq!(names.count(), 3, "working files were left behind");
    }
    assert!(lab.changes().await.is_empty());
    println!("{cut_short} of {rounds} cut short; writing takes {full:?}");
    assert!(cut_short > 1, "the test no longer kills anything in time");
}
