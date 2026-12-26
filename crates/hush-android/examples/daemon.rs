//! A daemon with pretend agents, for trying the app on an emulator without an account.
//! `tests/support` says what they do. It prints a pairing link for the emulator, whose
//! address for this computer is 10.0.2.2:
//!
//!     cargo run -p hush-android --example daemon -- /tmp/pretend 7799
//!
//! Every line typed starts a thread, as if from a computer: `run rm -rf target` makes the
//! phone ask. `\\n` stands for a line break. An empty line says no to all requests.

#[path = "../tests/support/mod.rs"]
mod support;

use hush_core::{
    agent::AgentSpec,
    harness::{HarnessKind, Permission},
    ids::ProjectId,
    orchestration::Orchestration,
    request::{Answer, RequestBody},
};
use hush_net::{
    Endpoint,
    client::{Connection, Credential, Options},
};
use hush_protocol::{Request, Response};
use std::{path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt as _, BufReader};

#[expect(
    clippy::disallowed_methods,
    reason = "Isolate the example before starting its runtime"
)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, port] = &args[..] else {
        panic!("usage: daemon <folder> <port>")
    };
    let (dir, port) = (PathBuf::from(dir), port.parse().expect("a port"));
    // Agents work in the folder too, so nothing here can touch the user's own files.
    let project = dir.join("shells");
    std::fs::create_dir_all(&project).expect("the folder can be made");
    support::pretend_installed(&dir.join("bin"));
    // Nothing of the user's can be found or run: there is no home and no other program.
    // SAFETY: there are no other threads yet.
    unsafe {
        std::env::set_var("PATH", dir.join("bin"));
        std::env::set_var("HOME", &dir);
    }
    let runtime = tokio::runtime::Runtime::new().expect("threads can be started");
    runtime.block_on(run(dir, project, port));
}

async fn run(dir: PathBuf, project: PathBuf, port: u16) {
    let socket = dir.join("run/hush.sock");
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let options = Options::new(Endpoint::Unix(socket), Credential::Local, "pretend");
        let daemon = Connection::open(options);
        let project = Request::AddProject {
            path: project.display().to_string(),
            name: None,
            trusted: true,
        };
        let Ok(Response::Project { project }) = daemon.call(project).await else {
            panic!("the daemon does not take the project")
        };
        tokio::spawn(console(daemon.clone(), project));
        // Codes end after a while, so there is a new one a minute.
        loop {
            if let Ok(Response::PairingCode { code, .. }) =
                daemon.call(Request::CreatePairingCode).await
            {
                println!("hush://10.0.2.2:{port}?code={code}");
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let served = support::serve(&dir, ([127, 0, 0, 1], port).into(), stop).await;
    served.expect("the daemon runs");
}

async fn console(daemon: Connection, project: ProjectId) {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.is_empty() {
            let answer = |body: &RequestBody| match body {
                RequestBody::Approval { .. } => Answer::Deny { reason: None },
                RequestBody::Question { .. } => Answer::Dismiss,
            };
            let requests: Vec<_> = {
                let view = daemon.view();
                let all = view.state.requests.values();
                all.map(|r| (r.id, answer(&r.body))).collect()
            };
            for (request, answer) in requests {
                let _ = daemon.call(Request::Answer { request, answer }).await;
            }
            continue;
        }
        let agent = AgentSpec {
            harness: HarnessKind::ClaudeCode,
            model: None,
            effort: None,
            permission: Permission::Ask,
        };
        let thread = Request::CreateThread {
            project,
            title: None,
            orchestration: Orchestration::Solo { agent },
            prompt: line.replace("\\n", "\n"),
            images: vec![],
            worktree: false,
        };
        if let Err(failure) = daemon.call(thread).await {
            println!("{}", failure.message);
        }
    }
}
