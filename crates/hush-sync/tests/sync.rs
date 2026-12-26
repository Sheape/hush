//! Whole plans and applies on made-up machines.

mod support;

use hush_core::harness::HarnessKind;
use hush_protocol::sync::{Action, Change, Conflict};
use hush_sync::Source;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use support::{CONFIGS, Lab, errors, expect, pretty, put};

const TRACKER: &str = r#"
[mcp.tracker]
command = "npx"
args = ["-y", "tracker-mcp"]
env = { TRACKER_TOKEN = { secret = "TRACKER_TOKEN" }, MODE = "fast" }

[mcp.web]
url = "https://example.org/mcp"
headers = { Authorization = { bearer = "WEB_TOKEN" }, X-Team = "blue" }
"#;

fn both() -> [Lab; 2] {
    [Lab::local(), Lab::ssh()]
}

/// Adds entries to every harness's own file, then takes them away again.
#[tokio::test]
async fn entries_come_and_go_without_a_trace() {
    for lab in both() {
        for (kind, path, text) in CONFIGS {
            lab.harness(kind);
            lab.write(path, text);
        }
        lab.write(".codex/AGENTS.md", include_str!("fixtures/AGENTS.md"));
        lab.manifest("");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        let original = lab.content();

        lab.manifest(&format!("{TRACKER}\n[instructions]\nfile = \"all.md\"\n"));
        put(&lab.config.join("all.md"), "Be brief.\n");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        let changes = lab.changes().await;
        assert!(changes.is_empty(), "{changes:#?}");

        // What each one ended up with, for the eye.
        let mut all = String::new();
        for (kind, path, _) in CONFIGS {
            all += &format!("==== {}\n{}\n", kind.label(), lab.read(path));
        }
        all += &format!("==== AGENTS.md\n{}", lab.read(".codex/AGENTS.md"));
        expect("servers.txt", &all);

        lab.manifest("");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        let now = lab.content();
        for (path, before) in &original {
            let (before, now) = (
                String::from_utf8_lossy(before),
                String::from_utf8_lossy(&now[path]),
            );
            assert_eq!(before, now, "{}", path.display());
        }
        assert_eq!(original.len(), now.len(), "{:?}", now.keys());
    }
}

/// Id, action and conflict of every change.
fn brief(changes: &[Change]) -> Vec<(&str, Action, Option<Conflict>)> {
    let changes = changes.iter();
    changes
        .map(|c| (c.id.as_str(), c.action, c.conflict))
        .collect()
}

#[tokio::test]
async fn the_user_is_asked_before_their_side_is_lost() {
    for lab in both() {
        lab.harness(HarnessKind::Codex);
        lab.harness(HarnessKind::Pi);
        lab.write(".codex/config.toml", include_str!("fixtures/codex.toml"));
        let id = "mcp/codex/tracker";
        let edit = |from: &str, to: &str| {
            let text = lab.read(".codex/config.toml");
            assert!(text.contains(from), "{text}");
            lab.write(".codex/config.toml", &text.replace(from, to));
        };
        let server = |arg: &str| {
            let only = "harnesses = [\"codex\"]";
            lab.manifest(&format!(
                "[mcp.tracker]\ncommand = \"npx\"\nargs = [\"{arg}\"]\n{only}"
            ));
        };

        server("one");
        assert_eq!(brief(&lab.changes().await), [(id, Action::Create, None)]);
        lab.sync(false).await;
        server("two");
        assert_eq!(brief(&lab.changes().await), [(id, Action::Change, None)]);
        lab.sync(false).await;

        // Edited by hand: kept, until picked.
        edit("\"two\"", "\"mine\"");
        server("three");
        let changes = lab.changes().await;
        assert_eq!(
            brief(&changes),
            [(id, Action::Change, Some(Conflict::Edited))]
        );
        assert!(changes[0].drifted);
        assert_eq!(
            changes[0].diff.as_deref(),
            Some("- args = mine\n+ args = three\n  command = npx\n")
        );
        assert!(lab.sync(false).await.is_empty());
        assert!(lab.read(".codex/config.toml").contains("mine"));
        lab.sync(true).await;
        assert!(lab.read(".codex/config.toml").contains("three"));

        // Settings hush knows nothing about are no conflict, and stay.
        edit("\"three\"]", "\"three\"]\nstartup_timeout_sec = 99 # slow");
        assert!(lab.changes().await.is_empty());
        server("four");
        lab.sync(false).await;
        assert!(
            lab.read(".codex/config.toml")
                .contains("[\"four\"]\nstartup_timeout_sec = 99 # slow")
        );

        // Removed by hand.
        lab.write(".codex/config.toml", include_str!("fixtures/codex.toml"));
        assert_eq!(
            brief(&lab.changes().await),
            [(id, Action::Create, Some(Conflict::Removed))]
        );
        assert!(lab.sync(false).await.is_empty());

        // Of the same name, but never hush's.
        let files = "[mcp.files]\ncommand = \"files\"\nharnesses = [\"codex\"]";
        lab.manifest(files);
        let changes = lab.changes().await;
        assert_eq!(
            brief(&changes),
            [("mcp/codex/files", Action::Change, Some(Conflict::Existing))]
        );
        lab.sync(false).await;
        assert_eq!(
            lab.read(".codex/config.toml"),
            include_str!("fixtures/codex.toml")
        );

        // Agreeing with the user is not owning it. Dropped from the manifest, it is
        // offered for removal once and then theirs again.
        lab.manifest(
            "[mcp.files]\ncommand = \"npx\"\nargs = [\"-y\", \"files-mcp\"]\n\
             env = { ROOT = \"/srv/files\" }\nharnesses = [\"codex\"]",
        );
        assert!(lab.changes().await.is_empty());
        lab.sync(false).await;
        lab.manifest("");
        let changes = lab.changes().await;
        assert_eq!(
            brief(&changes),
            [("mcp/codex/files", Action::Remove, Some(Conflict::Existing))]
        );
        lab.sync(false).await;
        assert!(lab.changes().await.is_empty());
        assert_eq!(
            lab.read(".codex/config.toml"),
            include_str!("fixtures/codex.toml")
        );
    }
}

#[tokio::test]
async fn links_modes_and_backups() {
    for lab in both() {
        lab.harness(HarnessKind::Codex);
        lab.write("dotfiles/codex.toml", include_str!("fixtures/codex.toml"));
        fs::create_dir_all(lab.home.join(".codex")).unwrap();
        symlink(
            "../dotfiles/codex.toml",
            lab.home.join(".codex/config.toml"),
        )
        .unwrap();
        let mode = |path: &str| {
            let meta = fs::symlink_metadata(lab.home.join(path)).unwrap();
            meta.permissions().mode() & 0o777
        };
        let set_mode = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(lab.home.join("dotfiles/codex.toml"), mode).unwrap();
        };
        set_mode(0o640);

        for round in 0..23 {
            lab.manifest(&format!("[mcp.tracker]\ncommand = \"v{round}\""));
            assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        }
        let link = fs::read_link(lab.home.join(".codex/config.toml")).unwrap();
        assert_eq!(link.to_str(), Some("../dotfiles/codex.toml"));
        assert_eq!(mode("dotfiles/codex.toml"), 0o640);
        assert!(lab.read("dotfiles/codex.toml").contains("v22"));

        let backups = lab.home.join(".local/state/hush/backups");
        let mut times: Vec<_> = fs::read_dir(backups)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        times.sort();
        assert_eq!(times.len(), 20);
        let real = lab.home.join("dotfiles/codex.toml");
        let last = times[19].join(real.strip_prefix("/").unwrap());
        assert!(fs::read_to_string(&last).unwrap().contains("v21"));
        assert_eq!(
            fs::metadata(&last).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(mode(".local/state/hush"), 0o700);

        // Files that hush creates are private, as some of them hold keys.
        lab.harness(HarnessKind::Pi);
        lab.sync(false).await;
        assert_eq!(mode(".pi/agent/mcp.json"), 0o600);
    }
}

#[tokio::test]
async fn skills_travel_whole() {
    for lab in both() {
        lab.harness(HarnessKind::ClaudeCode);
        lab.harness(HarnessKind::Codex);
        lab.skill("review", "# Review\n");
        let skill = lab.config.join("skills/review");
        put(&skill.join("scripts/run.sh"), "#!/bin/sh\necho hi\n");
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(skill.join("scripts/run.sh"), executable).unwrap();
        fs::write(skill.join("logo.png"), [0u8, 159, 146, 150, 10]).unwrap();
        symlink("scripts/run.sh", skill.join("run")).unwrap();
        put(&skill.join(".git/HEAD"), "ref: x\n");
        // A checkout elsewhere, linked into the folder.
        let elsewhere = lab.config.join("checkout/deploy");
        put(&elsewhere.join("SKILL.md"), "# Deploy\n");
        symlink(&elsewhere, lab.config.join("skills/deploy")).unwrap();
        // Would hand out whatever is there on this machine only.
        put(&lab.config.join("skills/leaky/SKILL.md"), "# Leaky\n");
        symlink("/etc/hosts", lab.config.join("skills/leaky/hosts")).unwrap();
        lab.manifest("[skills]\ninclude = [\"*\"]");

        let prepared = lab.plan().await;
        assert_eq!(
            prepared.plan.notes,
            ["Skill `leaky` is not handed out: hosts links out of the skill."]
        );
        assert_eq!(errors(&lab.apply(prepared, false).await), [""; 0]);
        let at = lab.home.join(".agents/skills/review");
        assert_eq!(
            fs::read(at.join("logo.png")).unwrap(),
            [0u8, 159, 146, 150, 10]
        );
        assert_eq!(
            fs::read_to_string(at.join("run")).unwrap(),
            "#!/bin/sh\necho hi\n"
        );
        assert!(!fs::symlink_metadata(at.join("run")).unwrap().is_symlink());
        assert_eq!(
            fs::metadata(at.join("scripts/run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(!at.join(".git").exists());
        let link = fs::read_link(lab.home.join(".claude/skills/deploy")).unwrap();
        assert_eq!(link.to_str(), Some("../../.agents/skills/deploy"));
        assert_eq!(lab.read(".claude/skills/deploy/SKILL.md"), "# Deploy\n");
        assert!(!lab.exists(".agents/skills/leaky"));

        // What runs leave behind is no edit.
        put(&at.join("scripts/__pycache__/x.pyc"), "");
        assert!(lab.changes().await.is_empty());

        // The record is lost, the marker is not.
        fs::remove_file(lab.home.join(".local/state/hush/applied.json")).unwrap();
        lab.skill("review", "# Review 2\n");
        assert_eq!(
            brief(&lab.changes().await),
            [("skill/review", Action::Change, None)]
        );
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        assert_eq!(lab.read(".claude/skills/review/SKILL.md"), "# Review 2\n");

        // The old folder is in the backups, and no working files are left.
        let backups = lab.home.join(".local/state/hush/backups");
        let mut times: Vec<_> = fs::read_dir(backups)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        times.sort();
        let kept = times
            .iter()
            .map(|t| t.join(at.strip_prefix("/").unwrap()).join("SKILL.md"));
        let kept: Vec<_> = kept.filter_map(|p| fs::read_to_string(p).ok()).collect();
        assert_eq!(kept, ["# Review\n"]);
        let names = fs::read_dir(lab.home.join(".agents/skills")).unwrap();
        let mut names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["deploy", "review"]);
    }
}

#[tokio::test]
async fn a_skill_folder_gone_missing_empties_no_machine() {
    let lab = Lab::local();
    lab.manifest("[skills]\ninclude = [\"*\"]");
    let error = Source::load(&lab.config).unwrap_err().to_string();
    assert!(error.starts_with("skills: No such file"), "{error}");
    lab.skill("one", "# One\n");
    lab.manifest("[skills]\ninclude = [\"one\", \"two\"]");
    let error = Source::load(&lab.config).unwrap_err().to_string();
    assert_eq!(error, "skill `two` is not in skills/");
}

/// A broken file, a missing variable and a harness that lacks a feature stop nothing else.
#[tokio::test]
async fn what_cannot_be_done_is_said_and_the_rest_is_done() {
    for mut lab in both() {
        for (kind, ..) in CONFIGS {
            lab.harness(kind);
        }
        lab.set_env("WEB_TOKEN", "a-value-nobody-sees");
        lab.write(".codex/config.toml", "model = \"x\"\nbroken = = 1\n");
        lab.write(".dsh/cordis.patch.yml", "[{id: theme}]\n");
        lab.manifest(TRACKER);
        let prepared = lab.plan().await;
        let notes = prepared.plan.notes.join("\n");
        pretty(
            "`TRACKER_TOKEN` is not set here; server `tracker` needs it.\n\
             Antigravity does not get server `tracker`: Antigravity can only store secrets in the file itself.\n\
             Antigravity does not get server `web`: Antigravity can only store secrets in the file itself.\n\
             dsh takes `TRACKER_TOKEN` for server `tracker` from its own credentials.\n\
             dsh takes `WEB_TOKEN` for server `web` from its own credentials.\n\
             ~/.codex/config.toml is left alone: line 2: extra `=`, expected nothing.\n\
             `tracker` cannot be changed in ~/.dsh/cordis.patch.yml: not a plain list of patches, so hush cannot add to it.\n\
             `web` cannot be changed in ~/.dsh/cordis.patch.yml: not a plain list of patches, so hush cannot add to it.",
            &notes,
        );
        let outcomes = lab.apply(prepared, false).await;
        assert_eq!(errors(&outcomes), [""; 0]);
        assert_eq!(
            lab.read(".codex/config.toml"),
            "model = \"x\"\nbroken = = 1\n"
        );
        assert_eq!(lab.read(".dsh/cordis.patch.yml"), "[{id: theme}]\n");
        for path in [
            ".claude.json",
            ".freehand/config.json",
            ".pi/agent/mcp.json",
        ] {
            assert!(lab.read(path).contains("${TRACKER_TOKEN}"), "{path}");
        }
        for seen in lab
            .snapshot()
            .iter()
            .filter(|(p, _)| !p.ends_with(".profile"))
        {
            let text = String::from_utf8_lossy(&seen.1.bytes);
            assert!(
                !text.contains("a-value-nobody-sees"),
                "{}",
                seen.0.display()
            );
        }
    }
}

#[tokio::test]
async fn secrets_in_the_users_files_are_never_shown() {
    let lab = Lab::local();
    lab.harness(HarnessKind::Pi);
    let secrets = [
        "hunter2",
        "short",
        "pw123",
        "ghp_abcdefghijklmnop1234",
        "deadbeef",
        "opensesame",
    ];
    lab.write(
        ".pi/agent/mcp.json",
        r#"{"mcpServers": {
            "a": {"command": "x", "args": ["--api-key", "hunter2", "--token=short"], "env": {"DB": "pw123"}},
            "b": {"url": "https://me:deadbeef@example.com/ghp_abcdefghijklmnop1234?key=opensesame"}
        }}"#,
    );
    lab.write(".codex/AGENTS.md", "x\n");
    lab.manifest("[mcp.a]\ncommand = \"x\"\n[mcp.b]\nurl = \"https://example.com/mcp\"");
    let prepared = lab.plan().await;
    assert_eq!(prepared.plan.changes.len(), 2);
    let shown = format!("{:?}", prepared.plan);
    for secret in secrets {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    let diffs: String = prepared
        .plan
        .changes
        .iter()
        .filter_map(|c| c.diff.clone())
        .collect();
    pretty(
        "- args = --api-key (hidden) --token=(hidden)\n  command = x\n- env.DB = (hidden)\n\
         - url = https://(hidden)@example.com/(hidden)?key=(hidden)\n+ url = https://example.com/mcp\n",
        &diffs,
    );
}

#[tokio::test]
async fn instructions_go_where_each_harness_looks() {
    for lab in both() {
        for (kind, ..) in CONFIGS {
            lab.harness(kind);
        }
        lab.write(".claude/CLAUDE.md", "@RTK.md\n");
        lab.write(".codex/AGENTS.md", "ignored\n");
        lab.write(".codex/AGENTS.override.md", "active\n");
        put(&lab.config.join("all.md"), "Be brief.");
        lab.manifest("[instructions]\nfile = \"all.md\"");
        lab.sync(false).await;
        assert!(lab.changes().await.is_empty());
        let block = "<!-- hush:begin id=global -->\nBe brief.\n<!-- hush:end id=global -->\n";
        assert_eq!(lab.read(".claude/CLAUDE.md"), format!("@RTK.md\n\n{block}"));
        assert_eq!(
            lab.read(".codex/AGENTS.override.md"),
            format!("active\n\n{block}")
        );
        assert_eq!(lab.read(".codex/AGENTS.md"), "ignored\n");
        for path in [
            ".gemini/AGENTS.md",
            ".freehand/AGENTS.md",
            ".pi/agent/AGENTS.md",
            ".dsh/AGENTS.md",
        ] {
            assert_eq!(lab.read(path), block, "{path}");
        }
        // A file here would keep OpenCode from reading the user's CLAUDE.md.
        assert!(!lab.exists(".config/opencode/AGENTS.md"));

        lab.manifest("[instructions]\nfile = \"all.md\"\nharnesses = [\"opencode\"]");
        let changes = lab.changes().await;
        let open = changes
            .iter()
            .find(|c| c.harness == Some(HarnessKind::OpenCode))
            .unwrap();
        assert!(open.note.as_ref().unwrap().contains("only while it has no"));
        lab.sync(false).await;
        // Files that were only hush's are gone, an empty one would still count.
        assert!(!lab.exists(".pi/agent/AGENTS.md"));
        assert_eq!(lab.read(".claude/CLAUDE.md"), "@RTK.md\n");
    }
}

#[tokio::test]
async fn moved_homes_are_followed() {
    for mut lab in both() {
        for (variable, path) in [
            ("CLAUDE_CONFIG_DIR", "c/claude"),
            ("CODEX_HOME", "c/codex"),
            ("FREEHAND_HOME", "c/freehand"),
            ("OPENCODE_CONFIG_DIR", "c/opencode"),
            ("PI_CODING_AGENT_DIR", "c/pi"),
            ("DSH_HOME", "c/dsh"),
        ] {
            let path = lab.home.join(path).display().to_string();
            fs::create_dir_all(&path).unwrap();
            lab.set_env(variable, &path);
        }
        for (kind, ..) in CONFIGS {
            lab.harness(kind);
        }
        lab.skill("one", "# One\n");
        lab.manifest("[skills]\ninclude = [\"one\"]\n[mcp.plain]\ncommand = \"plain\"");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        assert!(lab.changes().await.is_empty());
        for path in [
            "c/claude/.claude.json",
            "c/codex/config.toml",
            "c/freehand/config.json",
            "c/opencode/opencode.json",
            "c/pi/mcp.json",
            "c/dsh/cordis.patch.yml",
        ] {
            assert!(lab.read(path).contains("plain"), "{path}");
        }
        assert_eq!(lab.read("c/claude/skills/one/SKILL.md"), "# One\n");
        for path in [
            ".claude",
            ".claude.json",
            ".codex",
            ".pi",
            ".freehand",
            ".dsh",
            ".config",
        ] {
            assert!(!lab.exists(path), "{path}");
        }
    }
}

#[tokio::test]
async fn targets_and_overrides() {
    let lab = Lab::local();
    lab.harness(HarnessKind::Pi);
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    lab.manifest(&format!(
        r#"
        machines.lab.tags = ["dev"]
        mcp.by_name = {{ command = "x", targets = ["lab"] }}
        mcp.by_tag = {{ command = "x", targets = ["tag:dev"] }}
        mcp.by_os = {{ command = "x", targets = ["os:{os}"] }}
        mcp.not_other = {{ command = "x", targets = ["!nuc"] }}
        mcp.elsewhere = {{ command = "x", targets = ["nuc", "tag:build"] }}
        mcp.excluded = {{ command = "x", targets = ["*", "!tag:dev"] }}
        mcp.nowhere = {{ command = "x", targets = [] }}
        [mcp.special]
        command = "general"
        args = ["kept"]
        [mcp.special.on.lab]
        command = "exact"
        [mcp.special.on."tag:dev"]
        command = "group"
        [mcp.other_way]
        command = "local"
        args = ["dropped"]
        on.lab.url = "https://example.com"
        "#
    ));
    lab.sync(false).await;
    let found: serde_json::Value = serde_json::from_str(&lab.read(".pi/agent/mcp.json")).unwrap();
    let x = serde_json::json!({"command": "x"});
    let expected = serde_json::json!({"mcpServers": {
        "by_name": x, "by_tag": x, "by_os": x, "not_other": x,
        "special": {"command": "exact", "args": ["kept"]},
        "other_way": {"url": "https://example.com"},
    }});
    assert_eq!(found, expected);
}

#[test]
fn a_bad_manifest_is_explained_with_its_line() {
    let cases = [
        ("version = 2", 1, "version 2 needs a newer hush"),
        ("version = 1\n[mpc.x]", 2, "unknown field `mpc`"),
        (
            "version = 1\n\n[mcp.x]\ncomand = 'x'",
            4,
            "unknown field `comand`",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nurl = 'http://x'",
            2,
            "either `command` or `url`",
        ),
        (
            "version = 1\n[mcp.x]\nurl = 'http://x'\nargs = ['y']",
            2,
            "belong to a server with `command`",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nenv.A = 'ghp_abcdefghijklmnop1234'",
            4,
            "looks like a key",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nenv.A = { secret = 'sk-abcdefghijkl123456' }",
            4,
            "name of a variable",
        ),
        (
            "version = 1\n[mcp.x]\nurl = 'http://x'\nheaders.A = 'Bearer abc'",
            4,
            "looks like a key",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nargs = [\n'a',\n'Zm9vYmFyMTIzNDU2Nzg5MGFiY2RlZg']",
            4,
            "looks like a key",
        ),
        (
            "version = 1\n[mcp.x]\nurl = 'https://a:b@x.com/'",
            2,
            "login or key",
        ),
        (
            "version = 1\n[mcp.x]\nurl = 'https://x.com/?api_key=1'",
            2,
            "login or key",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nenv.A = '${B}'",
            4,
            "{ secret = \"NAME\" }",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\ntargets = ['os:windows']",
            4,
            "unknown system `windows`",
        ),
        (
            "version = 1\n[mcp.x]\ncommand = 'x'\nharnesses = ['cursor']",
            4,
            "unknown harness `cursor`; known are claude, codex, agy",
        ),
        (
            "version = 1\n[mcp.'a/b']\ncommand = 'x'",
            2,
            "not a usable name",
        ),
        (
            "version = 1\n[harness.claude]\n[harness.claude_code]",
            0,
            "`claude` appears twice",
        ),
        (
            "version = 1\n[harness.codex]\nversion = '1; rm'",
            3,
            "neither `latest` nor a version",
        ),
        (
            "version = 1\n[harness.codex]\ninstaller = 'apt'",
            3,
            "unknown variant `apt`",
        ),
        (
            "version = 1\n[tool.rg]\ncheck = 'rg'\ninstall = { windows = 'x' }",
            4,
            "expected a command",
        ),
        ("version = 1\n[mcp.x]\ncommand = ", 3, ""),
    ];
    for (text, line, message) in cases {
        let error = hush_sync::Manifest::parse(text).unwrap_err();
        assert!(error.message.contains(message), "{text}\n{error}");
        if line > 0 {
            assert_eq!(error.line, Some(line), "{text}\n{error}");
        }
        for secret in ["ghp_", "sk-abc", "Bearer abc", "Zm9v", "a:b@"] {
            assert!(!error.to_string().contains(secret), "{error}");
        }
    }
    // Long, but no keys.
    for text in [
        "@modelcontextprotocol/server-filesystem@2026.12.1",
        "/opt/homebrew/Cellar/python@3.14/3.14.2/bin/python3",
        "https://mcp.example.com/v2/organizations/streamable-http",
    ] {
        hush_sync::Manifest::parse(&format!(
            "version = 1\n[mcp.x]\ncommand = 'x'\nargs = ['{text}']"
        ))
        .unwrap();
    }
}

/// What the user added to a server stays when hush changes how it is reached.
#[tokio::test]
async fn the_users_own_settings_of_a_server_stay() {
    for lab in both() {
        for (kind, path, text) in CONFIGS {
            // dsh's example is outside of hush's block, where hush does not go.
            if kind != HarnessKind::DeepSeek {
                lab.harness(kind);
                lab.write(path, text);
            }
        }
        for server in ["command = \"other\"", "url = \"https://example.net/mcp\""] {
            lab.manifest(&format!("[mcp.files]\n{server}"));
            assert_eq!(errors(&lab.sync(true).await), [""; 0]);
            assert!(lab.changes().await.is_empty());
        }
        for (path, setting) in [
            (".claude.json", "\"timeout\": 9000"),
            (".codex/config.toml", "startup_timeout_sec = 20.5"),
            (".gemini/config/mcp_config.json", "\"disabled\": true"),
            (".freehand/config.json", "\"persistent\": true"),
            (".config/opencode/opencode.jsonc", "\"codemode\": false"),
            (".pi/agent/mcp.json", "\"directTools\": true"),
        ] {
            let text = lab.read(path);
            assert!(
                text.contains(setting) && text.contains("example.net"),
                "{text}"
            );
            assert!(!text.contains("files-mcp"), "{text}");
        }
    }
}

/// Comments above a removed table: its own go too, those of the section stay in place.
#[tokio::test]
async fn section_comments_outlive_the_first_entry_of_the_section() {
    let lab = Lab::local();
    lab.harness(HarnessKind::Codex);
    lab.write(
        ".codex/config.toml",
        "a = 1\n\n# servers\n\n# mine\n[mcp_servers.x]\ncommand = \"x\"\n\n# next\n[tui]\nb = 2\n",
    );
    lab.manifest("[mcp.x]\ncommand = \"x\"");
    lab.sync(false).await;
    lab.manifest("");
    lab.sync(true).await;
    pretty(
        "a = 1\n\n# servers\n\n# next\n[tui]\nb = 2\n",
        &lab.read(".codex/config.toml"),
    );
}

#[test]
fn the_documented_manifest_is_valid() {
    let doc = include_str!("../../../docs/config-sync.md");
    let (_, rest) = doc.split_once("```toml\n").unwrap();
    hush_sync::Manifest::parse(rest.split_once("```").unwrap().0).unwrap();
}

/// A server that hush wrote may have got settings from the user since.
#[tokio::test]
async fn removing_a_server_asks_first_if_the_user_added_to_it() {
    for lab in both() {
        lab.harness(HarnessKind::ClaudeCode);
        lab.harness(HarnessKind::Pi);
        lab.manifest("[mcp.x]\ncommand = \"x\"");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        for path in [".claude.json", ".pi/agent/mcp.json"] {
            let text = lab.read(path);
            lab.write(
                path,
                &text.replace("\"command\"", "\"timeout\": 9000, \"command\""),
            );
        }
        assert!(lab.changes().await.is_empty());

        lab.manifest("");
        let prepared = lab.plan().await;
        assert_eq!(prepared.plan.changes.len(), 2);
        for change in &prepared.plan.changes {
            assert_eq!(change.conflict, Some(Conflict::Edited), "{change:#?}");
            let note = change.note.as_deref().unwrap_or_default();
            assert!(note.contains("`timeout`"), "{note}");
        }
        lab.apply(prepared, false).await;
        for path in [".claude.json", ".pi/agent/mcp.json"] {
            assert!(lab.read(path).contains("9000"));
        }
        assert!(lab.changes().await.is_empty());
    }
}

/// The user finds another way to give Claude Code the skills. What is behind it is the
/// skill itself, not something to clean up.
#[tokio::test]
async fn a_link_that_is_no_longer_needed_takes_nothing_with_it() {
    for whole in [true, false] {
        let lab = Lab::local();
        lab.harness(HarnessKind::ClaudeCode);
        lab.skill("one", "# one\n");
        lab.manifest("[skills]\ninclude = [\"*\"]");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        fs::remove_file(lab.home.join(".claude/skills/one")).unwrap();
        if whole {
            fs::remove_dir(lab.home.join(".claude/skills")).unwrap();
            symlink("../.agents/skills", lab.home.join(".claude/skills")).unwrap();
        } else {
            lab.write(".claude/skills/one/SKILL.md", "# one\n");
        }
        assert!(lab.changes().await.is_empty(), "{:#?}", lab.changes().await);
        lab.sync(true).await;
        assert_eq!(lab.read(".claude/skills/one/SKILL.md"), "# one\n");
        assert_eq!(lab.read(".agents/skills/one/SKILL.md"), "# one\n");
    }
}

/// Agreeing with the manifest once does not make the user's server hush's to remove.
#[tokio::test]
async fn an_entry_that_was_the_users_is_never_removed_unasked() {
    for lab in both() {
        lab.harness(HarnessKind::Pi);
        let path = ".pi/agent/mcp.json";
        lab.write(path, "{\"mcpServers\": {\"x\": {\"command\": \"one\"}}}\n");
        lab.manifest("[mcp.x]\ncommand = \"one\"");
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        for command in ["two", "three"] {
            lab.manifest(&format!("[mcp.x]\ncommand = \"{command}\""));
            let changes = lab.changes().await;
            assert_eq!(brief(&changes), [("mcp/pi/x", Action::Change, None)]);
            assert_eq!(errors(&lab.sync(false).await), [""; 0]);
            assert!(lab.read(path).contains(command));
        }
        lab.manifest("");
        let changes = lab.changes().await;
        let asks = Some(Conflict::Existing);
        assert_eq!(brief(&changes), [("mcp/pi/x", Action::Remove, asks)]);
    }
}

/// Claude Code can only remove an entry and add another.
#[tokio::test]
async fn a_server_that_claude_code_does_not_take_leaves_the_old_one() {
    for lab in both() {
        lab.harness(HarnessKind::ClaudeCode);
        let old = r#"{
  "mcpServers": {
    "files": {"type": "stdio", "command": "mine", "env": {"KEY": "k"}}
  }
}"#;
        lab.write(".claude.json", old);
        lab.manifest("[mcp.files]\ncommand = \"bad\"");
        let claude = lab.home.join("first/claude");
        let script = fs::read_to_string(&claude).unwrap();
        let refuses =
            "elif args[1] == \"add-json\":\n    if '\"bad\"' in args[5]: sys.exit(\"refused\")\n";
        let script = script.replace("elif args[1] == \"add-json\":\n", refuses);
        lab.program("claude", &script);
        let said = errors(&lab.sync(true).await).join("");
        assert!(
            said.contains("refused") && !said.contains("put back"),
            "{said}"
        );
        let same = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(same(&lab.read(".claude.json")), same(old));

        // It takes nothing at all any more.
        lab.program("claude", &script.replace("in args[5]", "in '\"bad\"'"));
        let said = errors(&lab.sync(true).await).join("");
        let kept = said
            .split("It is in ~/")
            .nth(1)
            .unwrap()
            .trim_end_matches('.');
        assert!(lab.read(kept).contains("\"KEY\":\"k\""), "{said}");
    }
}

#[tokio::test]
async fn a_file_that_one_sync_changes_twice_is_backed_up_as_it_was() {
    for lab in both() {
        lab.harness(HarnessKind::Codex);
        let mine = "[mcp_servers.a]\ncommand = \"my-a\"\n\n[mcp_servers.b]\ncommand = \"my-b\"\n";
        lab.write(".codex/config.toml", mine);
        lab.manifest("[mcp.a]\ncommand = \"x\"\n[mcp.b]\ncommand = \"y\"");
        assert_eq!(errors(&lab.sync(true).await), [""; 0]);
        assert!(!lab.read(".codex/config.toml").contains("my-"));
        let backups = lab.home.join(".local/state/hush/backups");
        let kept = lab.snapshot_of(&backups).into_iter();
        let kept: Vec<_> = kept
            .filter(|(p, _)| p.ends_with(".codex/config.toml"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(String::from_utf8_lossy(&kept[0].1.bytes), mine);
    }
}

#[tokio::test]
async fn picking_a_conflict_does_not_overwrite_an_edit_after_review() {
    let lab = Lab::local();
    lab.assert_sealed();
    lab.harness(HarnessKind::Codex);
    let file = ".codex/config.toml";
    lab.write(file, "[mcp_servers.web]\ncommand = \"mine\"\n");
    lab.manifest("[mcp.web]\ncommand = \"shared\"\n");
    let prepared = lab.plan().await;
    let mut picks = hush_protocol::sync::Picks::default();
    picks.set(&prepared.plan, "mcp/codex/web", true);
    let selection = picks.on(&prepared.plan);
    assert_eq!(selection.counts(), (1, 0));
    let picked = selection.picked.clone();
    let edited = "[mcp_servers.web]\ncommand = \"newer\"\n";
    lab.write(file, edited);
    let outcomes = hush_sync::apply(prepared, &lab.target, &picked, &lab.running, |_, _| {}).await;
    assert_eq!(outcomes.len(), 1);
    assert!(
        outcomes[0]
            .error
            .as_ref()
            .unwrap()
            .contains("changed since")
    );
    assert_eq!(lab.read(file), edited);
}
