//! The made-up machines are sealed: no test can reach the files of whoever runs it.
//! Nothing here applies a plan, and the way out leads to a decoy.

mod support;

use hush_core::harness::HarnessKind;
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    process::Command,
};
use support::{CONFIGS, Lab, MOVERS, put};

fn furnish(lab: &Lab) {
    for (kind, ..) in CONFIGS {
        lab.harness(kind);
    }
    lab.skill("one", "# One\n");
    put(&lab.config.join("all.md"), "Be brief.\n");
    lab.manifest(
        "[skills]\ninclude = [\"*\"]\n[instructions]\nfile = \"all.md\"\n[mcp.x]\ncommand = \"x\"",
    );
}

#[tokio::test]
async fn both_guards_notice_every_way_out() {
    for ssh in [false, true] {
        for name in MOVERS {
            let mut lab = if ssh { Lab::ssh() } else { Lab::local() };
            furnish(&lab);
            lab.assert_sealed();
            lab.assert_inside(&lab.plan().await);
            let decoy = tempfile::tempdir().unwrap();
            lab.set_env(name, decoy.path().canonicalize().unwrap().to_str().unwrap());
            let caught = catch_unwind(AssertUnwindSafe(|| lab.assert_sealed()));
            assert!(caught.is_err(), "{name} was not noticed");
            let prepared = lab.unguarded_plan().await;
            let caught = catch_unwind(AssertUnwindSafe(|| lab.assert_inside(&prepared)));
            assert!(caught.is_err(), "the paths behind {name} were not noticed");
            assert_eq!(fs::read_dir(decoy.path()).unwrap().count(), 0);
        }
    }
}

/// Only the first guard can tell, so nothing is planned with these.
#[test]
fn programs_from_elsewhere_are_noticed() {
    for ssh in [false, true] {
        for path in [
            "/opt/homebrew/bin:/usr/bin:/bin",
            "/usr/bin:/bin:/usr/local/bin",
            "/usr/bin::/bin",
        ] {
            let mut lab = if ssh { Lab::ssh() } else { Lab::local() };
            lab.assert_sealed();
            lab.set_env("PATH", path);
            let caught = catch_unwind(AssertUnwindSafe(|| lab.assert_sealed()));
            assert!(caught.is_err(), "{path} was not noticed");
        }
    }
}

/// Not a test: runs with every variable set to a decoy.
#[tokio::test]
#[ignore = "started by the test below"]
async fn exposed() {
    if std::env::var_os("HUSH_TEST_EXPOSED").is_none() {
        return;
    }
    for lab in [Lab::local(), Lab::ssh()] {
        furnish(&lab);
        let changes = lab.plan().await.plan.changes;
        let open = changes
            .iter()
            .filter(|c| c.harness == Some(HarnessKind::OpenCode));
        let open: Vec<_> = open.map(|c| c.target.as_str()).collect();
        assert_eq!(open, ["~/.config/opencode/opencode.json"]);
    }
}

#[test]
fn the_environment_of_the_test_run_does_not_leak_in() {
    let decoy = tempfile::tempdir().unwrap();
    // Found, this would show up in the plan.
    let config = "{\"mcp\": {\"servers\": {}}}";
    put(&decoy.path().join("opencode/opencode.jsonc"), config);
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["exposed", "--exact", "--ignored"])
        .env("HUSH_TEST_EXPOSED", "1");
    for name in MOVERS {
        child.env(name, decoy.path());
    }
    let out = child.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(files(decoy.path()), 1);
}

fn files(dir: &Path) -> usize {
    let items = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    items.map(|p| if p.is_dir() { files(&p) } else { 1 }).sum()
}
