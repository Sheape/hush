//! The real `hush` program: a daemon process, its command line and the MCP bridge.

#[path = "../../hush-fleet/tests/support/fake_ssh.rs"]
mod fake_ssh;

use hush_core::{agent::*, harness::*, ids::ThreadId, orchestration::*, transcript::ItemBody};
use hush_net::{
    Endpoint,
    client::{Connection, Credential, Options, Status},
};
use hush_protocol::*;
use std::{
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

const HUSH: &str = env!("CARGO_BIN_EXE_hush");

struct Daemon {
    dir: tempfile::TempDir,
    process: Child,
    isolated: bool,
}

impl Daemon {
    /// `isolated` hides the user's harnesses and home folder.
    fn start(isolated: bool) -> Self {
        Self::start_with(isolated, &["daemon", "--local"])
    }

    fn start_with(isolated: bool, args: &[&str]) -> Self {
        // Socket paths have a short limit, which the usual temp folder comes close to.
        let dir = tempfile::Builder::new()
            .prefix("hush")
            .tempdir_in("/tmp")
            .unwrap();
        let process = run(&dir, isolated, args).spawn().unwrap();
        Self {
            dir,
            process,
            isolated,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        run(&self.dir, self.isolated, args)
    }

    async fn connect(&self) -> Connection {
        let socket = self.dir.path().join("run/daemon.sock");
        let options = Options::new(Endpoint::Unix(socket), Credential::Local, "test");
        let connection = Connection::open(options);
        let mut status = connection.watch_status();
        let online = status.wait_for(|s| matches!(s, Status::Online { .. }));
        tokio::time::timeout(Duration::from_secs(30), online)
            .await
            .expect("online")
            .unwrap();
        connection
    }

    /// Ask it to stop and wait until it has.
    fn stop(&mut self) {
        // SAFETY: the child has not been waited for, so the pid is still its own.
        unsafe { libc::kill(self.process.id() as i32, libc::SIGTERM) };
        assert!(self.process.wait().unwrap().success());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn run(dir: &tempfile::TempDir, isolated: bool, args: &[&str]) -> Command {
    let mut command = if isolated {
        let mut command = fake_ssh::command(HUSH);
        command.env("HOME", dir.path());
        command
    } else {
        Command::new(HUSH)
    };
    command
        .args(args)
        .env("HUSH_RUNTIME_ROOT", dir.path())
        .env("HUSH_DATA_DIR", dir.path())
        .env("HUSH_CONFIG_DIR", dir.path().join("config"))
        .env_remove("HUSH_SOCKET");
    command.stdin(Stdio::null());
    command
}

fn text(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn solo(harness: HarnessKind, model: &str) -> Orchestration {
    Orchestration::Solo {
        agent: spec(harness, model),
    }
}

fn spec(harness: HarnessKind, model: &str) -> AgentSpec {
    let model = Some(model.to_string());
    AgentSpec {
        harness,
        model,
        effort: None,
        permission: Permission::Full,
    }
}

async fn project(connection: &Connection, path: &Path) -> hush_core::ids::ProjectId {
    let path = path.display().to_string();
    match connection
        .call(Request::AddProject {
            path,
            name: None,
            trusted: true,
        })
        .await
    {
        Ok(Response::Project { project }) => project,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_without_harnesses_is_still_useful_and_survives_a_restart() {
    let mut daemon = Daemon::start(true);
    let connection = daemon.connect().await;
    connection.call(Request::RefreshHarnesses).await.unwrap();
    let project = project(&connection, daemon.dir.path()).await;
    let request = Request::CreateThread {
        project,
        title: None,
        orchestration: solo(HarnessKind::Codex, "any"),
        prompt: "hello".into(),
        images: vec![],
        worktree: false,
    };
    let refused = connection.call(request).await.unwrap_err();
    assert_eq!(
        refused.message,
        "Codex is not installed on this machine. To install it, run `curl -fsSL \
         https://chatgpt.com/codex/install.sh | sh` in a terminal there."
    );

    assert!(text(daemon.command(&["status"]).output().unwrap()).contains("0 agents running"));
    assert!(text(daemon.command(&["devices"]).output().unwrap()).contains("No device"));
    // Listening nowhere another device could reach, it says so rather than give a code.
    let pair = daemon.command(&["pair"]).output().unwrap();
    assert!(String::from_utf8_lossy(&pair.stderr).contains("Is Tailscale running?"));
    let second = daemon.command(&["daemon", "--local"]).output().unwrap();
    assert!(
        !second.status.success(),
        "two daemons must not share a database"
    );

    // The bridge offers nothing to someone without an agent's token.
    let bridge = daemon
        .command(&["mcp"])
        .env("HUSH_SOCKET", daemon.dir.path().join("run/daemon.sock"))
        .env("HUSH_AGENT_TOKEN", "made up")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    let ask = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
    let mut stdin = bridge.stdin.as_ref().unwrap();
    stdin
        .write_all(ask)
        .and_then(|()| stdin.write_all(b"\n"))
        .unwrap();
    let mut answer = String::new();
    use std::io::{BufRead, BufReader};
    let mut bridge = bridge;
    BufReader::new(bridge.stdout.take().unwrap())
        .read_line(&mut answer)
        .unwrap();
    assert!(answer.contains("error"), "{answer}");
    bridge.kill().unwrap();
    bridge.wait().unwrap();

    drop(connection);
    daemon.stop();
    daemon.process = daemon.command(&["daemon", "--local"]).spawn().unwrap();
    let connection = daemon.connect().await;
    assert!(connection.view().state.projects.contains_key(&project));
}

/// After a restart the old daemon, or another program, may hold the port for a while.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_in_use_is_opened_once_it_is_free() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap();
    let args = ["daemon", "--local", "--listen", &addr.to_string()];
    let mut daemon = Daemon::start_with(true, &args);
    daemon.connect().await;
    drop(taken);
    for _ in 0..200 {
        if std::net::TcpStream::connect(addr).is_ok() {
            return daemon.stop();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("it never listened");
}

/// launchd takes a while to end a service, and refuses to start another until then. This
/// launchctl does the same, and is the only program that `hush` can find.
#[cfg(target_os = "macos")]
#[test]
fn installing_waits_for_the_old_service_to_end() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // The state is `running`, `gone`, or how often it will still be seen.
    let script = r#"#!/bin/sh
cd "${0%/*}" || exit 1
echo "$1" >> log
read -r state < state
case "$1 $state" in
  "bootout running") echo 3 > state; echo "Boot-out failed: 36: Operation now in progress" >&2; exit 36;;
  "print gone") exit 113;;
  "print 0") echo gone > state; exit 113;;
  "print running") exit 0;;
  "print "*) echo $((state - 1)) > state;;
  "bootstrap gone") echo running > state;;
  *) echo "Bootstrap failed: 5: Input/output error" >&2; exit 5;;
esac
"#;
    std::fs::write(bin.join("launchctl"), script).unwrap();
    std::fs::set_permissions(bin.join("launchctl"), PermissionsExt::from_mode(0o755)).unwrap();
    for state in ["running", "gone"] {
        std::fs::write(bin.join("state"), format!("{state}\n")).unwrap();
        let out = Command::new(HUSH)
            .args(["service", "install"])
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(text(out).contains("is running"));
        assert_eq!(
            std::fs::read_to_string(bin.join("state")).unwrap(),
            "running\n"
        );
    }
    let log = std::fs::read_to_string(bin.join("log")).unwrap();
    assert_eq!(
        log.lines().filter(|l| *l == "bootstrap").count(),
        2,
        "{log}"
    );
    assert!(
        dir.path()
            .join("Library/LaunchAgents/dev.hush.daemon.plist")
            .exists()
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the signed-in Codex plan via scripts/test-live"]
async fn codex_edits_a_shared_page() {
    use hush_core::transcript::{ToolClass, ToolStatus};

    assert!(std::env::var("HUSH_LIVE_TEST").as_deref() == Ok("codex_edits_a_shared_page"));
    let mut daemon = Daemon::start(false);
    let connection = daemon.connect().await;
    connection
        .call_within(Duration::from_secs(90), Request::RefreshHarnesses)
        .await
        .unwrap();
    {
        let view = connection.view();
        let mut installed = view
            .state
            .machines
            .values()
            .flat_map(|m| &m.harnesses)
            .filter(|h| h.path.is_some());
        let codex = installed.next().expect("Codex not found");
        assert!(codex.kind == HarnessKind::Codex && installed.next().is_none());
        assert!(
            matches!(&codex.auth, AuthState::SignedIn { method: Some(m) } if m.starts_with("ChatGPT")),
            "Sign in to Codex with ChatGPT first"
        );
    }
    let folder = daemon.dir.path().join("work");
    std::fs::create_dir(&folder).unwrap();
    let agent = AgentSpec {
        harness: HarnessKind::Codex,
        model: Some("gpt-6-luna".into()),
        effort: Some(Effort::Low),
        permission: Permission::Ask,
    };
    let create = Request::CreateThread {
        project: project(&connection, &folder).await,
        title: None,
        orchestration: Orchestration::Solo { agent },
        prompt: "Reply only READY. Do not use tools.".into(),
        images: vec![],
        worktree: false,
    };
    let Ok(Response::Thread { thread }) = connection.call(create).await else {
        panic!("Could not start Codex")
    };
    let _watch = connection.watch_thread(thread);
    let agent = connection.view().state.threads[&thread].lead;
    let finished = || async {
        let mut updates = connection.updates();
        loop {
            updates.next().await.unwrap();
            match connection.view().state.agents[&agent].status {
                AgentStatus::Starting | AgentStatus::Working => continue,
                AgentStatus::Done => return,
                status => panic!("Unexpected Codex status: {status:?}"),
            }
        }
    };
    let limit = Duration::from_secs(120);
    tokio::time::timeout(limit, finished())
        .await
        .expect("first turn");
    let save = Request::SavePage {
        thread,
        base: 0,
        markdown: "# Trip\n\nMeet at Cedar Pier.\n\nBring tea.\n".into(),
        agent: None,
    };
    connection.call(save).await.unwrap();
    connection
        .call(Request::SetPageSharing {
            thread,
            enabled: true,
        })
        .await
        .unwrap();
    let edit = Request::Send {
        agent,
        text: "Use only hush MCP: call read_page, then edit_page once with the returned \
               revision. Replace just the meeting place with Oak Park. Reply DONE."
            .into(),
        images: vec![],
    };
    connection.call(edit).await.unwrap();
    tokio::time::timeout(limit, finished())
        .await
        .expect("edit turn");
    let read = Request::ReadPage {
        thread,
        revision: None,
    };
    let Response::Page { page } = connection.call(read).await.unwrap() else {
        panic!("Expected a Page")
    };
    daemon.stop();
    assert_eq!(page.markdown, "# Trip\n\nMeet at Oak Park.\n\nBring tea.\n");
    assert_eq!((page.revision, page.agent), (2, Some(agent)));
    assert!(
        page.history
            .iter()
            .map(|r| (r.revision, r.agent))
            .eq([(2, Some(agent)), (1, None)])
    );
    let view = connection.view();
    let calls = view.state.transcripts[&thread]
        .items
        .iter()
        .filter(|i| i.agent == agent)
        .filter_map(|i| match &i.body {
            ItemBody::Tool(t) if t.class == ToolClass::Mcp && t.status == ToolStatus::Ok => {
                Some(t.title.as_str())
            }
            _ => None,
        });
    assert!(calls.eq(["hush: read_page", "hush: edit_page"]));
}

/// Costs a few cents of plan usage: `cargo test -p hush -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the Claude and Codex plans"]
async fn a_claude_lead_delegates_to_a_codex_worker() {
    let mut daemon = Daemon::start(false);
    let connection = daemon.connect().await;
    let refresh = Duration::from_secs(90);
    connection
        .call_within(refresh, Request::RefreshHarnesses)
        .await
        .unwrap();
    let folder = daemon.dir.path().join("work");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("secret.txt"), "The word is marzipan.\n").unwrap();
    let project = project(&connection, &folder).await;
    let request = Request::CreateThread {
        project,
        title: None,
        orchestration: Orchestration::Orchestrator {
            lead: spec(HarnessKind::ClaudeCode, "haiku"),
            workers: vec![spec(HarnessKind::Codex, "gpt-6-luna")],
            limits: SpawnLimits::default(),
        },
        prompt: "This is a test of delegation. Use the hush spawn_agent tool to have a worker \
                 read secret.txt in the current folder and tell you the word in it. Do not read \
                 the file yourself. When you have its answer, reply with just the word."
            .into(),
        images: vec![],
        worktree: false,
    };
    let Ok(Response::Thread { thread }) = connection.call(request).await else {
        panic!()
    };
    let _watch = connection.watch_thread(thread);
    let done = tokio::time::timeout(Duration::from_secs(150), finished(&connection, thread)).await;
    print_thread(&connection, thread);
    done.expect("finished in time");

    let view = connection.view();
    let worker = view
        .state
        .thread_agents(thread)
        .find(|a| a.origin == AgentOrigin::Delegated);
    let worker = worker.expect("a worker was started");
    assert_eq!(worker.spec.harness, HarnessKind::Codex);
    let lead = view.state.threads[&thread].lead;
    let items = &view.state.transcripts[&thread].items;
    let last = items.iter().rev().find_map(|i| match &i.body {
        ItemBody::Text { text } if i.agent == lead => Some(text.clone()),
        _ => None,
    });
    assert!(last.unwrap().to_lowercase().contains("marzipan"));
    assert!(view.state.usage[&lead].tokens.output > 0);
    drop(view);
    daemon.stop();
}

async fn finished(connection: &Connection, thread: ThreadId) {
    loop {
        {
            let view = connection.view();
            let mut agents = view.state.thread_agents(thread).peekable();
            let begun = view.state.thread_agents(thread).count() > 1;
            let ended = |a: &Agent| !a.status.is_active() && a.queued.is_empty();
            if agents.peek().is_some() && agents.all(ended) && begun {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn print_thread(connection: &Connection, thread: ThreadId) {
    let view = connection.view();
    for a in view.state.thread_agents(thread) {
        println!(
            "{} {} {:?} {:?} {:?}",
            a.persona.name, a.role, a.status, a.spec, a.problem
        );
        println!("   {:?}", view.state.usage.get(&a.id));
    }
    for item in view
        .state
        .transcripts
        .get(&thread)
        .iter()
        .flat_map(|t| &t.items)
    {
        let name = &view.state.agents[&item.agent].persona.name;
        println!("{name}: {:.400}", format!("{:?}", item.body));
    }
}
