//! Do the real programs accept what hush writes? Runs the harnesses that are installed
//! here in a throwaway home, without a login and without calling a model. Only the named
//! programs are available inside the lab.
//!
//! `scripts/test-live --confirm hush-sync::live::the_harnesses_accept_what_hush_writes`

mod support;

use base64::{Engine as _, prelude::BASE64_STANDARD};
use hush_core::harness::HarnessKind;
use hush_sync::Target;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use support::{CONFIGS, Lab, errors, put};

const NAMES: [&str; 2] = ["tracker", "web"];

/// As the vendors document them.
const NO_UPDATES: [(&str, &str); 3] = [
    ("DISABLE_AUTOUPDATER", "1"),
    ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
    ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
];

/// The launcher's search path is not on the lab's PATH.
fn installed() -> Vec<(HarnessKind, PathBuf)> {
    let path = std::env::var_os("HUSH_LIVE_PATH").unwrap();
    let find = |kind: HarnessKind| {
        let mut found = std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(kind.binary()));
        let real = found.find(|p| p.is_file())?.canonicalize().unwrap();
        // The shims of mise and Vite+ lead to an installer, which has a name of its own.
        let own = real.file_name().is_some_and(|name| name == kind.binary());
        println!(
            "{}: {} {}",
            kind.label(),
            real.display(),
            if own { "" } else { "left out" }
        );
        own.then_some((kind, real))
    };
    HarnessKind::ALL.into_iter().filter_map(find).collect()
}

fn command(lab: &Lab, program: &str) -> Command {
    let Target::Local(env) = &lab.target else {
        unreachable!("the lab is on this machine")
    };
    let mut command = Command::new(lab.home.join("first").join(program));
    command.env_clear().envs(env).env("NO_COLOR", "1");
    command.current_dir(&lab.home).stdin(Stdio::null());
    command
}

fn say(lab: &Lab, program: &str, args: &[&str]) -> String {
    let out = command(lab, program).args(args).output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    println!("$ {program} {}\n{text}", args.join(" "));
    text
}

/// The servers a private OpenCode server knows. It ends when its stdin closes.
fn opencode(lab: &Lab) -> String {
    // Only for this server, which nothing but this test can reach.
    let mut child = command(lab, "opencode")
        .env("OPENCODE_PASSWORD", "throwaway")
        .args(["serve", "--stdio", "--hostname=127.0.0.1", "--port=0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = lines.next().unwrap().unwrap();
    let (_, port) = line.split_once("127.0.0.1:").unwrap();
    let port: String = port.chars().take_while(char::is_ascii_digit).collect();
    let login = BASE64_STANDARD.encode("opencode:throwaway");
    let mut answer = String::new();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(500));
        let mut stream = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
        let home = lab.home.display();
        write!(
            stream,
            "GET /api/mcp?location[directory]={home} HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Basic {login}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        answer.clear();
        stream.read_to_string(&mut answer).unwrap();
        if answer.contains("tracker") {
            break;
        }
    }
    drop(child.stdin.take());
    child.wait().unwrap();
    println!("opencode: {answer}");
    answer
}

#[tokio::test]
#[ignore = "runs the installed harnesses"]
async fn the_harnesses_accept_what_hush_writes() {
    assert!(
        std::env::var("HUSH_LIVE_TEST").as_deref() == Ok("the_harnesses_accept_what_hush_writes")
    );
    let installed = installed();
    assert!(!installed.is_empty(), "no harness is installed here");
    let mut lab = Lab::local();
    for (kind, real) in &installed {
        let program = hush_fleet::ssh::quote(real.to_str().unwrap()).unwrap();
        lab.program(
            kind.binary(),
            &format!("#!/bin/sh\nexec {program} \"$@\"\n"),
        );
    }
    for (name, value) in NO_UPDATES {
        lab.set_env(name, value);
    }
    lab.assert_sealed();
    for installer in ["npm", "npx", "node", "vp", "brew", "mise", "uv"] {
        let look = format!("command -v {installer}");
        let found = lab
            .target
            .run(&look, Duration::from_secs(10))
            .await
            .unwrap();
        assert!(
            found.code != Some(0) && found.output.is_empty(),
            "{installer} is in reach"
        );
    }
    let here = |name: &str| installed.iter().any(|(kind, _)| kind.binary() == name);
    for (kind, path, text) in CONFIGS {
        // Claude Code makes its own file.
        if here(kind.binary()) && kind != HarnessKind::ClaudeCode {
            // OpenCode starts what it finds, and nobody knows what npm has by that name.
            let text = text.replace("\"npx\", \"-y\", \"files-mcp\"", "\"/usr/bin/true\"");
            let text = text.replace("npx", "/usr/bin/true");
            let text = text.replace("https://example.com", "http://127.0.0.1:9");
            assert!(!text.contains("npx"));
            lab.write(path, &text);
        }
    }
    lab.skill(
        "hush-probe",
        "---\nname: hush-probe\ndescription: Says hello.\n---\nHello.\n",
    );
    put(&lab.config.join("all.md"), "Be brief.\n");
    let servers = "[skills]\ninclude = [\"*\"]\n[instructions]\nfile = \"all.md\"\n\
        [mcp.tracker]\ncommand = \"/usr/bin/true\"\nargs = [\"a b\", \"--flag\"]\n\
        env = { TRACKER_TOKEN = { secret = \"TRACKER_TOKEN\" }, MODE = \"fast\" }\n\
        [mcp.web]\nurl = \"http://127.0.0.1:9/mcp\"\nheaders = { Authorization = { bearer = \"WEB_TOKEN\" } }\n";
    lab.manifest(servers);
    let prepared = lab.plan().await;
    println!("{:#?}", prepared.plan.notes);
    assert_eq!(errors(&lab.apply(prepared, false).await), [""; 0]);
    let left = lab.changes().await;
    assert!(left.is_empty(), "{left:#?}");

    let knows = |text: &str, names: &[&str]| {
        for name in names {
            assert!(text.contains(name), "no {name} in {text}");
        }
    };
    if here("codex") {
        knows(&say(&lab, "codex", &["mcp", "list", "--json"]), &NAMES);
    }
    if here("claude") {
        // The layout that reading over ssh depends on.
        let state = lab.read(".claude.json");
        assert!(state.starts_with("{\n  \"") && state.contains("\n  \"mcpServers\": {\n"));
        knows(&say(&lab, "claude", &["mcp", "list"]), &NAMES);
    }
    if here("freehand") {
        knows(&say(&lab, "freehand", &["mcp", "list"]), &NAMES);
        knows(&say(&lab, "freehand", &["skills"]), &["hush-probe"]);
    }
    if here("agy") {
        // Both servers need a secret, which Antigravity cannot refer to.
        knows(&say(&lab, "agy", &["mcp", "list"]), &["files", "docs"]);
    }
    if here("opencode") {
        knows(&opencode(&lab), &NAMES);
    }

    // And without secrets, so that Antigravity gets some. Then all are taken away.
    lab.manifest("[mcp.plain]\ncommand = \"/usr/bin/true\"\nenv = { A = \"b\" }");
    assert_eq!(errors(&lab.sync(false).await), [""; 0]);
    if here("agy") {
        knows(
            &say(&lab, "agy", &["mcp", "list"]),
            &["files", "docs", "plain"],
        );
    }
    lab.manifest("");
    assert_eq!(errors(&lab.sync(false).await), [""; 0]);
    if here("claude") {
        let text = say(&lab, "claude", &["mcp", "list"]);
        assert!(!text.contains("plain") && !text.contains("tracker"));
    }
    if here("codex") {
        let text = say(&lab, "codex", &["mcp", "list", "--json"]);
        assert!(!text.contains("plain") && !text.contains("tracker"));
        assert!(text.contains("files"));
    }
}
