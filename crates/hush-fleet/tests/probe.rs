//! The probe script must outlive the processes it looks at, whichever awk runs it.
#![cfg(target_os = "linux")]

use std::{
    os::unix::fs::symlink,
    process::{Command, Stdio},
};

#[test]
fn processes_that_end_while_being_read_do_not_stop_the_probe() {
    let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/probe.sh");
    let churn = "while :; do /bin/true & /bin/true & /bin/true; wait; done";
    let mut churners: Vec<_> = (0..6)
        .map(|_| {
            let mut sh = Command::new("sh");
            sh.args(["-c", churn]).stderr(Stdio::null());
            sh.spawn().unwrap()
        })
        .collect();

    let path = std::env::var_os("PATH").unwrap();
    let mut failures = vec![];
    for awk in ["mawk", "gawk"] {
        let Some(awk) = std::env::split_paths(&path)
            .map(|dir| dir.join(awk))
            .find(|p| p.exists())
        else {
            println!("skipped: no {awk}");
            continue;
        };
        let bin = tempfile::tempdir().unwrap();
        symlink(&awk, bin.path().join("awk")).unwrap();
        let first = std::iter::once(bin.path().to_path_buf());
        let path = std::env::join_paths(first.chain(std::env::split_paths(&path))).unwrap();
        for _ in 0..5 {
            let mut sh = Command::new("sh");
            sh.args([probe, "0.05", "40"]).env("PATH", &path);
            let out = sh.output().unwrap();
            let samples = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.starts_with("E "))
                .count();
            if !out.status.success() || samples < 40 {
                let why = String::from_utf8_lossy(&out.stderr).into_owned();
                failures.push(format!("{} after {samples} samples: {why}", awk.display()));
            }
        }
    }
    for churner in &mut churners {
        churner.kill().unwrap();
        churner.wait().unwrap();
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
