//! Scripts and values on their way to another machine's shell.

#[path = "support/fake_ssh.rs"]
mod fake_ssh;

use fake_ssh::Machine;
use hush_fleet::ssh::{Host, SshError, quote};
use proptest::prelude::*;
use std::time::Duration;

const SOON: Duration = Duration::from_secs(60);

fn host(machine: &Machine) -> Host {
    Host::new(&machine.name, None).unwrap()
}

/// Text rich in what shells treat specially.
fn awkward() -> impl Strategy<Value = String> {
    let special = prop::sample::select(vec![
        "'",
        "\"",
        "\\",
        "$(id)",
        "`id`",
        "${HOME}",
        "\n",
        "\r",
        "*",
        "~",
        "-n",
        ";",
        "&",
        "#",
        "!",
        "%s",
        " ",
        "\t",
        "é",
        "\u{1b}[31m",
        "'\\''",
    ]);
    prop::collection::vec(
        prop_oneof![special.prop_map(String::from), any::<String>()],
        0..6,
    )
    .prop_map(|parts| parts.concat().replace('\0', ""))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..Default::default() })]

    #[test]
    fn values_and_input_reach_the_other_side_unchanged(
        values in prop::collection::vec(awkward(), 1..6),
        input in prop::collection::vec(any::<u8>(), 0..100_000),
        code in 0..=255i32,
        greeting in awkward(),
    ) {
        let machine = Machine::new();
        machine.greet(&greeting);
        let words: Vec<String> = values.iter().map(|v| quote(v).unwrap()).collect();
        let script = format!("printf '%s\\0' {}; cat; exit {code}", words.join(" "));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let out = runtime.block_on(host(&machine).run(&script, &input, SOON)).unwrap();
        let mut expected: Vec<u8> = values.iter().flat_map(|v| [v.as_bytes(), b"\0"].concat()).collect();
        expected.extend(input);
        prop_assert_eq!(out.stdout, expected);
        prop_assert_eq!(out.code, code);
    }
}

#[tokio::test]
async fn failures_say_what_to_do() {
    let machine = Machine::new();
    let cases = [
        (
            "Host key verification failed.\r\n",
            "Run `ssh NAME` once in a terminal",
        ),
        (
            "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.\n",
            "has changed",
        ),
        (
            "motd\nme@build: Permission denied (publickey).\r\n",
            "refused the login (me@build: Permission denied (publickey).)",
        ),
        (
            "ssh: connect to host build port 22: Connection refused\r\n",
            "cannot reach NAME: ssh: connect to host build port 22: Connection refused",
        ),
    ];
    for (stderr, expected) in cases {
        machine.refuse(stderr);
        let error = host(&machine).run("true", b"", SOON).await.unwrap_err();
        let expected = expected.replace("NAME", &machine.name);
        assert!(error.to_string().contains(&expected), "{error}");
    }
}

#[tokio::test]
async fn a_script_that_dies_or_hangs_is_an_error() {
    let machine = Machine::new();
    let host = host(&machine);
    let died = host.run("echo part; kill -9 $$", b"", SOON).await;
    assert!(matches!(died, Err(SshError::Lost { .. })), "{died:?}");

    // As when Tailscale SSH waits for someone to open a page.
    let wait = Duration::from_secs(5);
    let script = "echo 'visit https://login.example/x' >&2; sleep 30";
    let error = host.run(script, b"", wait).await.unwrap_err();
    assert!(
        error
            .to_string()
            .ends_with("within 5 s: visit https://login.example/x"),
        "{error}"
    );
}

/// A test once installed a real package because a login shell put Homebrew first.
#[tokio::test]
async fn tests_reach_neither_the_real_home_nor_installed_programs() {
    let machine = Machine::new();
    let show = "\"$SHELL\" -lic 'printf \"%s\\n%s\\n\" \"$HOME\" \"$PATH\"'";
    let there = host(&machine).run(show, b"", SOON).await.unwrap().stdout;
    let mut sh = std::process::Command::new("sh");
    let here = sh.args(["-c", show]).output().unwrap().stdout;
    let ours = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .canonicalize()
        .unwrap();
    for shown in [there, here] {
        let shown = String::from_utf8(shown).unwrap();
        let (home, path) = shown.trim().split_once('\n').unwrap();
        let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
        for dir in path
            .split(':')
            .filter(|d| !system.contains(d))
            .chain([home])
        {
            assert!(std::path::Path::new(dir).starts_with(&ours), "{dir}");
        }
    }
}
