//! Check the environment delivered by the offline runner, before any test setup.

#[path = "support/fake_ssh.rs"]
mod fake_ssh;

use std::{env, path::Path, process::Command};

#[test]
fn a_new_test_and_its_children_start_sealed() {
    for key in env::vars_os().map(|(key, _)| key) {
        assert!(
            matches!(
                key.to_str().unwrap(),
                "HOME"
                    | "PATH"
                    | "TMPDIR"
                    | "SHELL"
                    | "USER"
                    | "LANG"
                    | "HUSH_FAKE_SSH"
                    | "HUSH_RUNTIME_ROOT"
                    | "RUSTC"
                    | "GIT_CONFIG_NOSYSTEM"
                    | "CARGO_NET_OFFLINE"
                    | "PROPTEST_CASES"
                    | "PROPTEST_RNG_SEED"
                    | "RUST_TEST_THREADS"
            ),
            "unexpected inherited variable: {key:?}"
        );
    }
    let threads = env::var("RUST_TEST_THREADS")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!((1..=16).contains(&threads));
    assert!(
        env::var("PROPTEST_RNG_SEED")
            .unwrap()
            .parse::<u64>()
            .is_ok()
    );
    fake_ssh::seal();
    let root = fake_ssh::root();
    let tmp = env::temp_dir();
    assert_eq!(
        tmp.parent(),
        Some(Path::new("/tmp").canonicalize().unwrap().as_path())
    );
    assert!(tmp.is_dir());
    let child = Command::new("sh")
        .args([
            "-c",
            r#"
        test "$(command -v ssh)" = "$HUSH_FAKE_SSH/bin/ssh" || exit 1
        for name in claude codex opencode agy freehand dsh pi npm npx brew mise uv vp curl; do
            if command -v "$name" >/dev/null; then exit 1; fi
        done
        "$SHELL" -lic 'printf "%s\n%s\n" "$HOME" "$PATH"'
    "#,
        ])
        .output()
        .unwrap();
    assert!(child.status.success());
    let dir = root.display();
    assert_eq!(
        String::from_utf8(child.stdout).unwrap(),
        format!("{dir}/home\n{dir}/bin:{dir}/tools\n")
    );
}

#[test]
fn fake_ssh_forgets_the_callers_environment_and_finds_only_the_fake_installer() {
    let machine = fake_ssh::Machine::new();
    machine.install("npm", "#!/bin/sh\nexit 1\n");
    let root = fake_ssh::root();
    let decoy = tempfile::tempdir().unwrap();
    let child = Command::new(root.join("bin/ssh"))
        .env_clear()
        .env("HUSH_FAKE_SSH", &root)
        .env("TMPDIR", env::temp_dir())
        .env("HOME", decoy.path())
        .env("PATH", decoy.path())
        .env("SHELL", decoy.path())
        .env("HUSH_TEST_SSH", "decoy")
        .env("CODEX_HOME", decoy.path())
        .env("XDG_CONFIG_HOME", decoy.path())
        .args(["--", &machine.name, r#""$SHELL" -lic 'test -z "$CODEX_HOME$XDG_CONFIG_HOME$HUSH_TEST_SSH" && command -v npm'"#])
        .output().unwrap();
    assert!(child.status.success());
    assert_eq!(
        String::from_utf8(child.stdout).unwrap().trim(),
        machine.home.join("first/npm").to_str().unwrap()
    );
}

#[test]
fn the_offline_runner_refuses_live_test_options_before_building() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/test-isolation");
    let decoy = tempfile::tempdir().unwrap();
    fake_ssh::script_file(
        &decoy.path().join("cargo"),
        "#!/bin/sh\n: > \"$HOME/called\"; exit 1\n",
    );
    for option in ["--ignored", "--include-ignored"] {
        let out = Command::new(&script)
            .env_clear()
            .env("HOME", decoy.path())
            .env("PATH", decoy.path())
            .args(["--", option])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(!decoy.path().join("called").exists());
        assert!(String::from_utf8_lossy(&out.stderr).contains("offline test"));
    }
}

#[test]
fn a_custom_target_seals_tests_but_not_cargo_run() {
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/test-isolation-runner");
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("custom-target");
    std::fs::create_dir(&target).unwrap();
    let link = temp.path().join("target");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let command = |binary: &Path| {
        let mut cmd = Command::new(&runner);
        cmd.arg(binary)
            .env_clear()
            .env("HOME", temp.path())
            .env("HUSH_TEST_SSH", "decoy")
            .env("CODEX_HOME", temp.path())
            .env("RUST_TEST_THREADS", "3")
            .env("PROPTEST_RNG_SEED", "57");
        cmd
    };
    for layout in [
        "debug/deps/guard",
        "debug/build/crate/0123456789abcdef/out/guard-0123456789abcdef",
    ] {
        let binary = link.join(layout);
        fake_ssh::script_file(
            &binary,
            r#"#!/bin/sh
set -eu
[ -z "${CODEX_HOME-}${HUSH_TEST_SSH-}" ]
[ "$HOME" = "$HUSH_FAKE_SSH/home" ]
[ "${HUSH_FAKE_SSH%/*}" = "$1/tmp" ]
[ "$RUST_TEST_THREADS:$PROPTEST_RNG_SEED" = 3:57 ]
"#,
        );
        assert!(command(&binary).arg(&target).status().unwrap().success());
        assert_eq!(std::fs::read_dir(target.join("tmp")).unwrap().count(), 0);
        for option in ["--ignored", "--include-ignored"] {
            let out = command(&binary).arg(option).output().unwrap();
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("offline tests"));
        }
    }
    let app = link.join("debug/hush");
    fake_ssh::script_file(
        &app,
        r#"#!/bin/sh
[ "$HUSH_TEST_SSH" = decoy ] && [ "$1" = --ignored ] && [ "$2" = 'space here' ]
"#,
    );
    assert!(
        command(&app)
            .args(["--ignored", "space here"])
            .status()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn ssh_and_jobserver_share_only_the_fixtures_private_runtime() {
    use hush_core::ids::AgentId;
    use hush_fleet::{
        cores::{Jobserver, Scope},
        ssh::Host,
    };
    use std::{
        fs,
        os::unix::fs::{FileTypeExt, PermissionsExt},
        time::Duration,
    };

    let machine = fake_ssh::Machine::new();
    let host = Host::new(&machine.name, None).unwrap();
    let out = host
        .run("true", b"", Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    let dir = fs::read_dir(env::temp_dir())
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("hush-"))
        .expect("SSH control directory in private TMPDIR")
        .path();
    let metadata = dir.symlink_metadata().unwrap();
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o077, 0);
    let scope = Scope::agent(AgentId::new());
    let server = Jobserver::new(&scope, 2).unwrap();
    let fifo = dir.join(format!("{scope}.jobs"));
    assert!(fifo.symlink_metadata().unwrap().file_type().is_fifo());
    drop(server);
    assert!(!fifo.exists());
}

#[test]
fn only_exact_names_are_offered_for_live_machines_and_installed_harnesses() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/test-live");
    let output = fake_ssh::command(script).arg("--list").output().unwrap();
    assert!(output.status.success());
    let list = String::from_utf8(output.stdout).unwrap();
    for name in [
        "hush-fleet::real_machine::jobs_on_a_real_machine",
        "hush-sync::live::the_harnesses_accept_what_hush_writes",
        "hush::daemon::codex_edits_a_shared_page",
    ] {
        assert!(list.lines().any(|line| line == name));
        let rejected = fake_ssh::command(script).arg(name).output().unwrap();
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("--confirm"));
    }
}
