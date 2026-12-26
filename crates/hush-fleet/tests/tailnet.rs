//! Recorded answers of the Tailscale CLI, given by a stand-in for it.

use hush_fleet::tailnet::{TailnetError, Tailscale};
use std::{fs, os::unix::fs::symlink, path::PathBuf};
use tempfile::TempDir;

/// A `tailscale` that runs `script` and answers with a fixture as `$1`.
fn cli(fixture: &str, script: &str) -> (TempDir, Tailscale) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tailscale");
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let answer = fixtures.join(fixture);
    // Linux refuses to run a program that was just written if another test starts one at
    // that moment, so the program is a link and only what it reads is new.
    symlink(fixtures.join("tailscale"), &path).unwrap();
    let script = format!("answer='{}'\n{script}\n", answer.display());
    fs::write(directory.path().join("script"), script).unwrap();
    (directory, Tailscale::at(&path))
}

const STATUS: &str = r#"[ "$*" = "status --json" ] && cat "$answer""#;

#[tokio::test]
async fn lists_machines_that_could_be_added() {
    let (_directory, tailscale) = cli("tailscale-status-owner.json", STATUS);
    let peers = tailscale.peers().await.unwrap();
    let found: Vec<_> = peers
        .iter()
        .map(|p| (&*p.name, &*p.os, p.online, p.owner.as_deref().unwrap()))
        .collect();
    // Not in it: two phones and a machine whose key expired.
    let expected = [
        ("host-7", "linux", true, "user-2@example.com"),
        ("host-8", "linux", true, "tag:t1"),
        ("host-9", "linux", true, "tag:t1"),
    ];
    assert_eq!(found, expected);
    for peer in &peers {
        let name = peer.dns_name.as_ref().unwrap();
        assert!(name.starts_with(&format!("{}.", peer.name)) && !name.ends_with('.'));
        assert!(peer.address.is_ipv4());
    }
}

#[tokio::test]
async fn leaves_out_machines_of_people_this_one_is_shared_with() {
    let (_directory, tailscale) = cli("tailscale-status-shared-in.json", STATUS);
    let peers = tailscale.peers().await.unwrap();
    let found: Vec<_> = peers.iter().map(|p| (&*p.name, p.online)).collect();
    assert_eq!(
        found,
        [("host-5", false)],
        "it is off now, but may be added"
    );
}

#[tokio::test]
async fn says_when_tailscale_is_off() {
    let off = r#"echo '{"BackendState":"Stopped","Peer":null,"User":null}'"#;
    let (_directory, tailscale) = cli("tailscale-status-owner.json", off);
    let error = tailscale.peers().await.unwrap_err();
    assert!(matches!(error, TailnetError::NotConnected(state) if state == "Stopped"));
}

#[tokio::test]
async fn names_the_machine_behind_an_address() {
    let whois = r#"[ "$*" = "whois --json 100.64.0.1:1234" ] && cat "$answer""#;
    for (fixture, login, tags) in [
        (
            "tailscale-whois-tagged.json",
            "tagged-devices",
            vec!["tag:t1"],
        ),
        (
            "tailscale-whois-shared-in-peer.json",
            "user-1@example.com",
            vec![],
        ),
    ] {
        let (_directory, tailscale) = cli(fixture, whois);
        for address in ["100.64.0.1:1234", "[::ffff:100.64.0.1]:1234"] {
            let node = tailscale
                .whois(address.parse().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!((&*node.id, &*node.login), ("n001CNTRL", login));
            assert_eq!(node.tags, tags);
        }
    }
}

#[tokio::test]
async fn a_stranger_is_no_error_but_a_failure_is() {
    let address = "192.0.2.1:80".parse().unwrap();
    let (_directory, tailscale) = cli("", "echo 'peer not found' >&2; exit 1");
    assert_eq!(tailscale.whois(address).await.unwrap(), None);
    let (_directory, tailscale) = cli("", "echo 'no daemon' >&2; exit 1");
    let error = tailscale.whois(address).await.unwrap_err();
    assert!(error.to_string().contains("no daemon"));
}

/// Asks the real one. Changes nothing.
#[tokio::test]
#[ignore = "needs Tailscale"]
async fn live() {
    let tailscale = Tailscale::find().expect("installed");
    let peers = tailscale.peers().await.unwrap();
    println!(
        "{} peers, {} online",
        peers.len(),
        peers.iter().filter(|p| p.online).count()
    );
    let peer = peers.first().expect("a peer");
    let node = tailscale
        .whois((peer.address, 1).into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(node.id, peer.id);
    let nobody = "192.0.2.1:80".parse().unwrap();
    assert_eq!(tailscale.whois(nobody).await.unwrap(), None);
}
