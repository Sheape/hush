//! The made-up machines are sealed: no test can reach the files of whoever runs it.
//! Nothing here applies a plan, and the way out leads to a decoy.

mod support;

use hush_core::harness::HarnessKind;
use std::{
    fs,
    os::unix::fs::symlink,
    panic::{AssertUnwindSafe, catch_unwind},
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

#[tokio::test]
async fn the_environment_of_the_test_run_does_not_leak_in() {
    for name in MOVERS {
        assert!(
            std::env::var_os(name).is_none(),
            "{name} leaked into the test"
        );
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

#[tokio::test]
async fn traversal_and_links_are_refused_even_for_files_not_yet_created() {
    for mut lab in [Lab::local(), Lab::ssh()] {
        furnish(&lab);
        let mut prepared = lab.plan().await;
        for target in ["~/../outside", "~/missing/../../outside"] {
            prepared.plan.changes[0].target = target.into();
            assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_inside(&prepared))).is_err());
        }
        let path = lab.home.join("../outside");
        lab.set_env("CODEX_HOME", path.to_str().unwrap());
        assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_sealed())).is_err());
        lab.set_env("CODEX_HOME", lab.home.join(".codex").to_str().unwrap());
        lab.assert_sealed();
        symlink("not-yet-created", lab.home.join(".codex")).unwrap();
        lab.assert_sealed();
        let decoy = tempfile::tempdir().unwrap();
        symlink(decoy.path(), lab.home.join("not-yet-created")).unwrap();
        prepared.plan.changes[0].target = "~/.codex/config.toml".into();
        assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_inside(&prepared))).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_sealed())).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| lab.write(".codex/config.toml", ""))).is_err());
        assert_eq!(fs::read_dir(decoy.path()).unwrap().count(), 0);
    }
}

#[test]
fn neither_a_real_shell_nor_an_installer_link_can_replace_a_fixture() {
    for mut lab in [Lab::local(), Lab::ssh()] {
        let decoy = tempfile::tempdir().unwrap();
        let npm = decoy.path().join("npm");
        fs::write(&npm, "never run").unwrap();
        fs::create_dir(lab.home.join("first")).unwrap();
        let link = lab.home.join("first/npm");
        symlink(&npm, &link).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_sealed())).is_err());
        fs::remove_file(link).unwrap();
        lab.assert_sealed();
        lab.set_env("SHELL", "/bin/sh");
        assert!(catch_unwind(AssertUnwindSafe(|| lab.assert_sealed())).is_err());
    }
}
