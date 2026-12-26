//! Jobs from start to end, on a fake machine and on this one.

#[path = "support/fake_ssh.rs"]
mod fake_ssh;

use fake_ssh::Machine;
use hush_core::{
    fleet::{CoreSet, JobState, Os},
    ids::JobId,
};
use hush_fleet::{
    job::{JobEvent, JobHandle, JobSpec, Target, preflight, start},
    ssh::Host,
};
use proptest::prelude::*;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::sync::mpsc::Receiver;

fn on(machine: &Machine) -> Target {
    Target::Ssh(Host::new(&machine.name, None).unwrap())
}

fn spec(cwd: &Path, argv: &[&str]) -> JobSpec {
    JobSpec {
        id: JobId::new(),
        cwd: cwd.into(),
        argv: argv.iter().map(|a| a.to_string()).collect(),
        cores: None,
        fetch: vec![],
        env: vec![],
        include: vec![],
    }
}

fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    // The user's own ignore rules must not hide what a test creates.
    git(dir.path(), &["config", "core.excludesFile", "/dev/null"]);
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let git = Command::new("git").arg("-C").arg(dir).args(args).status();
    assert!(git.unwrap().success(), "git {args:?}");
}

#[derive(Debug)]
struct Done {
    state: JobState,
    output: String,
    notes: Vec<String>,
}

async fn finish(mut events: Receiver<JobEvent>) -> Done {
    let (mut output, mut notes, mut state) = (String::new(), vec![], None);
    while let Some(event) = events.recv().await {
        match event {
            JobEvent::Output(text) => output += &text,
            JobEvent::Note(text) => notes.push(text),
            JobEvent::State(next) => state = Some(next),
        }
    }
    let state = state.unwrap();
    Done {
        state,
        output,
        notes,
    }
}

async fn run(target: Target, spec: JobSpec) -> Done {
    let (_handle, events) = start(target, spec);
    finish(events).await
}

async fn succeed(target: Target, spec: JobSpec) -> Done {
    let done = run(target, spec).await;
    assert_eq!(done.state, JobState::Exited { code: 0 }, "{done:?}");
    done
}

/// The one copy of a project on a machine.
fn copy(machine: &Machine) -> PathBuf {
    let work = machine.home.join(".cache/hush/work");
    let mut found = fs::read_dir(work).unwrap();
    let copy = found.next().unwrap().unwrap().path().join("tree");
    assert!(found.next().is_none(), "a project has one copy");
    copy
}

// ---- Random trees ----

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    File { content: Vec<u8>, mode: u32 },
    Link(String),
}

type Tree = BTreeMap<String, Node>;

/// Few names, so that a file, a link and a folder often take each other's place.
fn name() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "a",
        "-rf",
        "with space",
        "new\nline",
        "it's $(id) \"`x`\"",
        "é*\\",
        "--",
        "\u{1b}[0m",
    ])
}

fn node() -> impl Strategy<Value = Node> {
    let content = prop::collection::vec(any::<u8>(), 0..3000);
    let mode = prop::sample::select(vec![0o644, 0o755, 0o600, 0o444]);
    let file = (content, mode).prop_map(|(content, mode)| Node::File { content, mode });
    let link = prop::collection::vec(name(), 1..3).prop_map(|to| Node::Link(to.join("/")));
    prop_oneof![4 => file, 1 => link]
}

fn tree() -> impl Strategy<Value = Tree> {
    let path = prop::collection::vec(name(), 1..4).prop_map(|p| p.join("/"));
    prop::collection::vec((path, node()), 0..12).prop_map(|entries| {
        let mut tree = Tree::new();
        for (path, node) in entries {
            let below = |a: &str, b: &str| a.starts_with(&format!("{b}/"));
            if !tree.keys().any(|k| below(k, &path) || below(&path, k)) {
                tree.insert(path, node);
            }
        }
        tree
    })
}

/// Change `dir` from one tree to the next, leaving equal files alone.
fn write(dir: &Path, before: &Tree, tree: &Tree) {
    for (path, node) in before {
        if tree.get(path) != Some(node) {
            fs::remove_file(dir.join(path)).unwrap();
        }
        // Git has no empty folders, so neither may the comparison.
        let mut folder = Path::new(path).parent();
        while let Some(f) = folder.filter(|f| *f != Path::new("")) {
            let _ = fs::remove_dir(dir.join(f));
            folder = f.parent();
        }
    }
    for (path, node) in tree {
        if before.get(path) == Some(node) {
            continue;
        }
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match node {
            Node::Link(to) => symlink(to, path).unwrap(),
            Node::File { content, mode } => {
                fs::write(&path, content).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(*mode)).unwrap();
            }
        }
    }
}

/// Everything below `dir`, with empty folders as a name ending in a slash.
fn read(dir: &Path) -> Tree {
    fn walk(root: &Path, dir: &Path, tree: &mut Tree) {
        let entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
        let name = |p: &Path| p.strip_prefix(root).unwrap().to_str().unwrap().to_string();
        if entries.is_empty() && dir != root {
            tree.insert(name(dir) + "/", Node::Link(String::new()));
        }
        for path in entries.iter().map(|e| e.path()) {
            let meta = path.symlink_metadata().unwrap();
            if meta.is_dir() {
                walk(root, &path, tree);
                continue;
            }
            let node = match meta.is_symlink() {
                true => Node::Link(fs::read_link(&path).unwrap().to_str().unwrap().into()),
                false => Node::File {
                    content: fs::read(&path).unwrap(),
                    mode: meta.permissions().mode() & 0o777,
                },
            };
            tree.insert(name(&path), node);
        }
    }
    let mut tree = Tree::new();
    walk(dir, dir, &mut tree);
    tree
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 10, max_shrink_iters: 40, ..Default::default() })]

    #[test]
    fn a_copy_follows_every_change_and_keeps_build_output(
        trees in prop::collection::vec(tree(), 1..4),
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (machine, repo) = (Machine::new(), repo());
        fs::write(repo.path().join(".git/info/exclude"), "/target\n").unwrap();
        let mut before = Tree::new();
        for (round, tree) in trees.into_iter().enumerate() {
            write(repo.path(), &before, &tree);
            if round == 0 {
                git(repo.path(), &["add", "-A"]);
            }
            let build = "mkdir -p target && echo x >> target/log && cat target/log";
            let done = runtime.block_on(succeed(on(&machine), spec(repo.path(), &["sh", "-c", build])));
            prop_assert_eq!(done.output, "x\n".repeat(round + 1));

            let mut there = read(&copy(&machine));
            there.remove("target/log");
            prop_assert_eq!(&there, &tree);
            before = tree;
        }
    }

    #[test]
    fn results_come_back_as_they_were_made(tree in tree()) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (machine, repo) = (Machine::new(), repo());
        fs::write(repo.path().join("keep"), "mine").unwrap();
        // Made on the other machine only, as a build does.
        let made = machine.home.join("made");
        fs::create_dir(&made).unwrap();
        write(&made, &Tree::new(), &tree);
        let mut spec = spec(repo.path(), &["sh", "-c", "cp -RPp ~/made 'out put'"]);
        spec.fetch = vec!["./out put".into()];
        // A result from before is replaced.
        fs::create_dir(repo.path().join("out put")).unwrap();
        let done = runtime.block_on(succeed(on(&machine), spec));

        let mut here = read(&repo.path().join("out put"));
        here.remove("/");
        prop_assert_eq!(here, tree, "{:?}", done.notes);
        prop_assert_eq!(fs::read(repo.path().join("keep")).unwrap(), b"mine");
    }
}

// ---- Sending ----

#[tokio::test]
async fn secrets_stay_unless_named() {
    let (machine, repo) = (Machine::new(), repo());
    let files = [
        "src/main.rs",
        ".env",
        ".env.example",
        "a/server.pem",
        "test/ca.pem",
    ];
    for file in files {
        let path = repo.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    git(repo.path(), &["add", "-A"]);
    let mut spec = spec(repo.path(), &["true"]);
    spec.include = vec!["test/ca.pem".into()];
    let done = succeed(on(&machine), spec).await;
    let there: Vec<String> = read(&copy(&machine)).into_keys().collect();
    assert_eq!(there, [".env.example", "src/main.rs", "test/ca.pem"]);
    let note = "not sent, as they look like secrets: .env, a/server.pem";
    assert!(done.notes.iter().any(|n| n == note), "{:?}", done.notes);
}

#[tokio::test]
async fn only_changes_travel_and_a_broken_transfer_is_repaired() {
    let (machine, repo) = (Machine::new(), repo());
    for i in 0..20 {
        fs::write(repo.path().join(format!("f{i}")), "1").unwrap();
    }
    let sent = |done: &Done| -> Option<String> {
        done.notes.iter().find(|n| n.starts_with("sent")).cloned()
    };
    let job = || spec(repo.path(), &["cat", "f1", "f2"]);
    let first = succeed(on(&machine), job()).await;
    assert!(sent(&first).unwrap().starts_with("sent 20 files"));
    assert_eq!(sent(&succeed(on(&machine), job()).await), None);

    // Same size, and the modification time set back, as some tools do.
    let f1 = repo.path().join("f1");
    let modified = fs::metadata(&f1).unwrap().modified().unwrap();
    fs::write(&f1, "2").unwrap();
    fs::File::options()
        .write(true)
        .open(&f1)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    // This transfer dies after the old files were cleared away.
    machine.install(
        "tar",
        "#!/bin/sh\nhead -c 100 >/dev/null; echo 'disk full' >&2; exit 2\n",
    );
    let done = run(on(&machine), job()).await;
    let JobState::Failed { reason } = done.state else {
        panic!("{done:?}")
    };
    assert!(reason.contains("disk full"), "{reason}");
    fs::remove_file(machine.home.join("first/tar")).unwrap();
    fs::remove_file(repo.path().join("f3")).unwrap();

    let done = succeed(on(&machine), job()).await;
    assert_eq!(done.output, "21");
    assert!(sent(&done).unwrap().starts_with("sent 1 files"), "{done:?}");
    assert!(!copy(&machine).join("f3").exists());
}

#[tokio::test]
async fn submodules_and_subfolders_work_and_other_folders_are_refused() {
    let (machine, repo, library) = (Machine::new(), repo(), repo());
    fs::write(library.path().join("lib.c"), "int x;").unwrap();
    git(library.path(), &["add", "-A"]);
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    git(
        library.path(),
        &[&who[..], &["commit", "-qm", "x"]].concat(),
    );
    let from = library.path().to_str().unwrap();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "--quiet",
        "add",
        from,
        "deps/lib",
    ];
    git(repo.path(), &add);
    fs::create_dir(repo.path().join("app")).unwrap();
    fs::write(repo.path().join("app/main.c"), "").unwrap();

    let job = spec(&repo.path().join("app"), &["ls", ".", "../deps/lib"]);
    let done = succeed(on(&machine), job).await;
    assert_eq!(done.output, ".:\nmain.c\n\n../deps/lib:\nlib.c\n");

    let plain = tempfile::tempdir().unwrap();
    let done = run(on(&machine), spec(plain.path(), &["true"])).await;
    let JobState::Failed { reason } = done.state else {
        panic!("{done:?}")
    };
    assert!(reason.contains("is not in a git repository"), "{reason}");
}

// ---- Fetching ----

/// The other machine answers with an archive made to write outside the job's folder.
#[tokio::test]
async fn a_hostile_archive_cannot_leave_the_folder() {
    let (machine, repo, outside) = (Machine::new(), repo(), tempfile::tempdir().unwrap());
    let outside = outside.path().canonicalize().unwrap();
    symlink(&outside, repo.path().join("mine")).unwrap();
    fs::create_dir(repo.path().join("out")).unwrap();
    symlink(&outside, repo.path().join("out/leaves")).unwrap();
    fs::write(repo.path().join("main.rs"), "mine").unwrap();

    let mut tar = tar::Builder::new(Vec::new());
    let mut entry = |kind: tar::EntryType, name: &str, link: &str| {
        let mut header = tar::Header::new_gnu();
        // Written by hand, because the library refuses to make such names.
        let old = header.as_old_mut();
        old.name[..name.len()].copy_from_slice(name.as_bytes());
        old.linkname[..link.len()].copy_from_slice(link.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o4755);
        let content: &[u8] = if kind.is_file() { b"evil" } else { b"" };
        header.set_size(content.len() as u64);
        header.set_cksum();
        tar.append(&header, content).unwrap();
    };
    use tar::EntryType as T;
    let absolute = outside.join("absolute");
    entry(T::Regular, "../evil", "");
    entry(T::Regular, "out/../../evil", "");
    entry(T::Regular, absolute.to_str().unwrap(), "");
    entry(T::Regular, "unasked", "");
    entry(T::Regular, "out/.GIT/hooks/post-checkout", "");
    entry(T::Regular, "out/leaves/evil", "");
    entry(T::Symlink, "out/up", "../..");
    entry(T::Regular, "out/up/evil", "");
    entry(T::Symlink, "out/a", "/etc");
    // Inside as text, outside once `root` has been followed.
    entry(T::Symlink, "out/root", "..");
    entry(T::Symlink, "out/trick", "root/../x");
    // Asked for by name, and somewhere else in the project by way of a link.
    entry(T::Regular, "out/root/main.rs", "");
    entry(T::Regular, "out/root/new/file", "");
    entry(T::Symlink, "out/git", "../.git");
    entry(T::Regular, "out/git/hooks/post-commit", "");
    entry(T::Link, "out/hosts", "/etc/hosts");
    entry(T::Fifo, "out/fifo", "");
    entry(T::Regular, "out/good", "");
    entry(T::Link, "out/twin", "out/good");
    let archive = tar.into_inner().unwrap();
    fs::write(machine.home.join("archive"), archive).unwrap();

    let mut job = spec(repo.path(), &["mkdir", "-p", "out"]);
    job.fetch = vec!["out".into()];
    // Only in effect once the project has been sent, which needs the real one.
    job.argv = ["sh", "-c", "mkdir -p out; mv ~/later ~/first"]
        .map(Into::into)
        .into();
    fake_ssh::script_file(
        &machine.home.join("later/tar"),
        "#!/bin/sh\ncat ~/archive\n",
    );
    let done = succeed(on(&machine), job).await;

    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{done:?}");
    assert!(!repo.path().parent().unwrap().join("evil").exists());
    assert_eq!(fs::read(repo.path().join("main.rs")).unwrap(), b"mine");
    assert!(!repo.path().join("new").exists());
    assert!(!repo.path().join(".git/hooks/post-commit").exists());
    let mut here = read(&repo.path().join("out"));
    let link = |to: &str| Node::Link(to.into());
    assert_eq!(here.remove("leaves"), Some(link(outside.to_str().unwrap())));
    let good = Node::File {
        content: b"evil".into(),
        mode: 0o755,
    };
    let expected = [
        ("git", link("../.git")),
        ("good", good.clone()),
        ("root", link("..")),
        ("twin", good.clone()),
        // The link was refused, so this went into a plain folder.
        ("up/evil", good),
    ];
    assert_eq!(here, Tree::from(expected.map(|(k, v)| (k.into(), v))));
    assert_eq!(done.notes.last().unwrap(), "fetched 3 files");
}

#[tokio::test]
async fn a_folder_behind_a_link_can_be_fetched() {
    let (machine, repo) = (Machine::new(), repo());
    fs::create_dir_all(repo.path().join("build/out")).unwrap();
    symlink("build/out", repo.path().join("out")).unwrap();
    let make = "rm -rf out; mkdir -p out/deep; echo a > out/deep/made";
    let mut job = spec(repo.path(), &["sh", "-c", make]);
    job.fetch = vec!["out".into()];
    let done = succeed(on(&machine), job).await;
    let made = fs::read(repo.path().join("build/out/deep/made"));
    assert_eq!(made.unwrap(), b"a\n", "{done:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_machines_can_fill_one_folder_at_once() {
    let (machines, repo) = ([Machine::new(), Machine::new()], repo());
    let job = |name: &str| {
        let make = format!("mkdir out; for i in $(seq 300); do echo {name}$i > out/{name}$i; done");
        let mut job = spec(repo.path(), &["sh", "-c", &make]);
        job.fetch = vec!["out".into()];
        job
    };
    let [a, b] = &machines;
    tokio::join!(succeed(on(a), job("a")), succeed(on(b), job("b")));
    for name in ["a", "b"]
        .iter()
        .flat_map(|n| (1..=300).map(move |i| format!("{n}{i}")))
    {
        let text = fs::read_to_string(repo.path().join("out").join(&name));
        assert_eq!(text.unwrap(), format!("{name}\n"));
    }
    assert_eq!(fs::read_dir(repo.path().join("out")).unwrap().count(), 600);
}

/// A formatter, a build script or a stray `rm` can change the copy.
#[tokio::test]
async fn a_job_finds_the_project_as_it_is_here_whatever_the_last_one_did_to_the_copy() {
    let (machine, repo) = (Machine::new(), repo());
    for name in ["edited", "gone", "same", "odd name\n"] {
        fs::write(repo.path().join(name), "here").unwrap();
    }
    symlink("same", repo.path().join("link")).unwrap();
    let job = |script: &str| spec(repo.path(), &["sh", "-c", script]);
    let first = "echo there > edited; rm gone; ln -sf gone link; echo x > built; rm odd*";
    succeed(on(&machine), job(first)).await;
    let done = succeed(on(&machine), job("cat edited gone link odd*; cat built")).await;
    assert_eq!(done.output, "herehereherehere".to_string() + "x\n");
    let sent = done.notes.iter().any(|n| n.starts_with("sent 4 files"));
    assert!(sent, "{done:?}");
}

#[tokio::test]
async fn paths_to_fetch_are_checked_on_both_sides() {
    let (machine, repo) = (Machine::new(), repo());
    for path in ["/etc/hosts", "../x", "a/../../x", ".", "", ".git/hooks"] {
        let mut job = spec(repo.path(), &["true"]);
        job.fetch = vec![path.into()];
        let done = run(on(&machine), job).await;
        assert!(matches!(done.state, JobState::Failed { .. }), "{path}");
    }
    fs::write(machine.home.join("private"), "x").unwrap();
    let make = "ln -s ~ home; echo a > made; exit 3";
    let mut job = spec(repo.path(), &["sh", "-c", make]);
    job.fetch = ["home/private", "nope", "made"].map(Into::into).into();
    let done = run(on(&machine), job).await;
    assert_eq!(done.state, JobState::Exited { code: 3 });
    let notes = [
        "home/private is outside the job's workspace; not fetched",
        "nope does not exist",
        "fetched 1 files",
    ];
    assert_eq!(done.notes, notes);
    assert!(!repo.path().join("home").exists());
    assert_eq!(fs::read(repo.path().join("made")).unwrap(), b"a\n");
}

// ---- Running ----

#[tokio::test]
async fn output_is_whole_text_in_order_and_codes_pass_through() {
    let (machine, repo) = (Machine::new(), repo());
    for target in [on(&machine), Target::Local] {
        // Pieces end inside characters, and NULs look like the start of the end mark.
        let script = r"i=0; while [ $i -lt 300 ]; do
            printf 'é\342\202'; printf '\254\0' >&2; printf '\0hush-end'; i=$((i+1)); done
            printf 'last \377\360\237'; exit 255";
        let (_handle, mut events) = start(target.clone(), spec(repo.path(), &["sh", "-c", script]));
        let mut output = String::new();
        let mut last = None;
        while let Some(event) = events.recv().await {
            match event {
                JobEvent::Output(text) => output += &text,
                JobEvent::State(state) => last = Some(state),
                JobEvent::Note(_) => {}
            }
        }
        assert_eq!(last, Some(JobState::Exited { code: 255 }));
        let expected = "é€\0\0hush-end".repeat(300) + "last \u{fffd}\u{fffd}";
        assert_eq!(output, expected);

        // A job reacts to ^C like a command typed in a terminal.
        let interrupt = &["sh", "-c", "kill -INT $$; echo ignored"];
        let done = run(target, spec(repo.path(), interrupt)).await;
        assert_eq!(done.state, JobState::Exited { code: 130 }, "{done:?}");
        assert_eq!(done.output, "");
    }
}

#[tokio::test]
async fn commands_see_the_login_path_their_settings_and_exact_arguments() {
    let (machine, repo) = (Machine::new(), repo());
    fs::write(
        machine.home.join(".profile"),
        "echo hello; PATH=$HOME/tools:$PATH\n",
    )
    .unwrap();
    fake_ssh::script_file(
        &machine.home.join("tools/mytool"),
        "#!/bin/sh\nprintf '%s|' \"$@\" \"$SECRET\" \"$CARGO_BUILD_JOBS\"\n",
    );
    let odd = [
        "",
        "$HOME ${HOME} $(id)",
        "a'b\"c",
        "*",
        "-n",
        "two\nlines",
        "\\",
    ];
    let mut job = spec(repo.path(), &[&["mytool"], &odd[..]].concat());
    job.env = vec![("SECRET".into(), "it's $1".into())];
    job.cores = Some(CoreSet::from_iter([0]));
    let done = succeed(on(&machine), job).await;
    assert_eq!(done.output, odd.join("|") + "|it's $1|1|");

    let done = run(on(&machine), spec(repo.path(), &["no-such-tool"])).await;
    assert_eq!(done.state, JobState::Exited { code: 127 });
    assert!(done.output.contains("no-such-tool"), "{done:?}");

    let look = preflight(&on(&machine)).await.unwrap();
    assert_eq!(look.os == Os::MacOs, cfg!(target_os = "macos"));
    assert!(look.cores > 0 && look.disk_free_bytes > 0, "{look:?}");
    let git = look.tools.iter().find(|t| t.name == "git").unwrap();
    assert!(git.version.starts_with("git version"), "{look:?}");
}

#[tokio::test]
async fn jobs_on_one_copy_take_turns() {
    let (machine, repo) = (Machine::new(), repo());
    let script = "mkdir busy && sleep 1 && rmdir busy";
    let job = || run(on(&machine), spec(repo.path(), &["sh", "-c", script]));
    let (a, b, c) = tokio::join!(job(), job(), job());
    for done in [&a, &b, &c] {
        assert_eq!(done.state, JobState::Exited { code: 0 }, "{done:?}");
    }
    let waited = [a, b, c].into_iter().flat_map(|d| d.notes);
    let waited = waited.filter(|n| n.starts_with("waiting for another job"));
    assert!(waited.count() >= 1);
}

/// Starts a job whose shell ignores TERM and has a child in another process group, and
/// returns the pids of both.
async fn stubborn(target: Target, repo: &Path) -> (JobHandle, Receiver<JobEvent>, Vec<u32>) {
    let script = "trap '' TERM; set -m; sleep 300 & echo $$ $! .; while :; do sleep 1; done";
    let (handle, mut events) = start(target, spec(repo, &["sh", "-c", script]));
    let mut output = String::new();
    while !output.contains('.') {
        match events.recv().await.unwrap() {
            JobEvent::Output(text) => output += &text,
            JobEvent::State(JobState::Failed { reason }) => panic!("{reason}"),
            _ => {}
        }
    }
    let pids = output.split_whitespace().filter_map(|p| p.parse().ok());
    (handle, events, pids.collect())
}

fn alive(pid: &u32) -> bool {
    let ps = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    // In a container nobody may collect the dead.
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[tokio::test]
async fn cancelled_and_dropped_jobs_leave_nothing_running() {
    let (machine, repo) = (Machine::new(), repo());
    for target in [on(&machine), Target::Local] {
        let (handle, events, pids) = stubborn(target.clone(), repo.path()).await;
        assert!(pids.len() == 2 && pids.iter().all(alive), "{pids:?}");
        handle.cancel();
        assert_eq!(finish(events).await.state, JobState::Cancelled);
        assert!(!pids.iter().any(alive), "{pids:?} survived");

        let (handle, events, pids) = stubborn(target, repo.path()).await;
        drop((handle, events));
        let started = Instant::now();
        while pids.iter().any(alive) {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{pids:?} survived"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[tokio::test]
async fn what_a_job_leaves_in_the_background_ends_with_it() {
    let repo = repo();
    let script = "sleep 300 & echo $!";
    let done = succeed(Target::Local, spec(repo.path(), &["sh", "-c", script])).await;
    assert!(!alive(&done.output.trim().parse().unwrap()));
}

#[tokio::test]
async fn a_flood_of_output_waits_for_its_reader_and_can_be_cancelled() {
    let repo = repo();
    let (handle, mut events) = start(Target::Local, spec(repo.path(), &["yes"]));
    while !matches!(events.recv().await, Some(JobEvent::Output(_))) {}
    // Nobody reads for a while, then the job ends all the same.
    tokio::time::sleep(Duration::from_secs(1)).await;
    handle.cancel();
    let done = finish(events).await;
    assert_eq!(done.state, JobState::Cancelled);
    assert!(done.output.len() < 1024 * 1024, "{}", done.output.len());
}
