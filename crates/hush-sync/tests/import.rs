//! A first manifest from an existing setup.

mod support;

use hush_core::harness::HarnessKind;
use hush_protocol::sync::{Action, Conflict};
use std::os::unix::fs::symlink;
use support::{CONFIGS, Lab, differing, errors};

const SECRETS: [&str; 4] = ["hunter2", "pw-in-args", "ghp_abcdefghijklmnop1234", "tok3n"];

fn furnish(lab: &Lab) {
    for (kind, path, text) in CONFIGS {
        lab.harness(kind);
        lab.write(path, text);
    }
    lab.write(
        ".pi/agent/mcp.json",
        r#"{"mcpServers": {
            "files": {"command": "npx", "args": ["-y", "files-mcp"]},
            "db": {"command": "/opt/db", "env": {"DB_PASSWORD": "hunter2", "MODE": "ro", "HOST": "${DB_HOST}"}},
            "args": {"command": "x", "args": ["--password", "pw-in-args"]},
            "where": {"command": "x", "cwd": "/srv"},
            "hub": {"url": "https://hub.example.com", "headers": {"Authorization": "Bearer ghp_abcdefghijklmnop1234"}}
        }}"#,
    );
    let codex = lab.read(".codex/config.toml");
    let more = "\n[mcp_servers.fwd]\ncommand = \"fwd\"\nenv_vars = [\"FWD_TOKEN\"]\n\
                [mcp_servers.off]\ncommand = \"off\"\nenabled = false\n\
                [mcp_servers.api]\nurl = \"https://api.example.com\"\nbearer_token_env_var = \"API\"\n\
                env_http_headers = { X-Key = \"API_KEY\" }\nhttp_headers = { Cookie = \"tok3n\" }\n";
    lab.write(".codex/config.toml", &(codex + more));
    lab.write(".agents/skills/shared/SKILL.md", "# Shared\n");
    lab.write(".agents/skills/not-a-skill/README.md", "x\n");
    lab.write(".claude/skills/own/SKILL.md", "# Own\n");
    lab.write("app/skill/SKILL.md", "# From an app\n");
    symlink("../../app/skill", lab.home.join(".agents/skills/app")).unwrap();
    symlink(
        "../../.agents/skills/shared",
        lab.home.join(".claude/skills/shared"),
    )
    .unwrap();
}

#[tokio::test]
async fn an_import_describes_the_machine_without_its_secrets() {
    for lab in [Lab::local(), Lab::ssh()] {
        furnish(&lab);
        let before = lab.snapshot();
        let import = lab.import().await;
        assert_eq!(
            differing(&before, &lab.snapshot()),
            [""; 0].map(std::path::PathBuf::from)
        );
        let said = format!("{}\n{}", import.manifest, import.notes.join("\n"));
        for secret in SECRETS {
            assert!(!said.contains(secret), "{secret} in\n{said}");
        }
        assert_eq!(
            import.skills().collect::<Vec<_>>(),
            ["app", "own", "shared"]
        );
        support::expect("import.txt", &said.replace("os:linux", "os:macos"));
        import.save(&lab.config).unwrap();
        assert!(import.save(&lab.config).is_err(), "overwrote a manifest");

        // Nothing that is there conflicts, except where a secret was taken out.
        let changes = lab.changes().await;
        let conflicts = changes.iter().filter(|c| c.conflict.is_some());
        let conflicts: Vec<_> = conflicts.map(|c| c.id.as_str()).collect();
        assert_eq!(conflicts, ["mcp/codex/api", "mcp/pi/db", "mcp/pi/hub"]);
        assert!(
            changes
                .iter()
                .all(|c| c.conflict == Some(Conflict::Existing) || c.action == Action::Create)
        );
        assert_eq!(errors(&lab.sync(true).await), [""; 0]);
        assert!(lab.changes().await.is_empty());
        // The server with the secret in it now names a variable.
        assert!(lab.read(".pi/agent/mcp.json").contains("${DB_PASSWORD}"));
    }
}

#[tokio::test]
async fn an_empty_machine_gives_a_valid_manifest() {
    let lab = Lab::local();
    lab.harness(HarnessKind::Pi);
    let import = lab.import().await;
    import.save(&lab.config).unwrap();
    assert!(lab.changes().await.is_empty());
}
