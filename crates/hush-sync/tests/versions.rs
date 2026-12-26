//! Finding out what installed a harness and updating it by the same way. The installers
//! are fakes that write down how they were called.

mod support;

use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_protocol::sync::Subject;
use hush_sync::Source;
use std::{fs, os::unix::fs::symlink};
use support::{Lab, errors, put, settled};

/// Answers questions about the newest version from `newest`, and "installs" by setting
/// the version of every harness to what `after` says.
const INSTALLER: &str = r#"#!/bin/sh
me=$(basename "$0")
newest=$(cat "$HOME/newest")
case "$me $*" in
  "brew info"*--cask*) echo "Warning: old"; echo "{\"casks\":[{\"version\":\"$newest,77\"}]}"; exit ;;
  "brew info"*) echo "{\"formulae\":[{\"versions\":{\"stable\":\"$newest\"}}]}"; exit ;;
  "mise latest"*) echo "$newest"; exit ;;
  "mise which"*) cat "$HOME/plugin"; exit ;;
  curl*pypi*) echo "{\"info\":{\"version\":\"$newest\"}}"; exit ;;
  curl*) echo "{\"name\":\"x\",\"version\":\"$newest\"}"; exit ;;
esac
echo "$me $*" >>"$HOME/log"
cp "$HOME/after" "$HOME/version"
"#;

const HARNESS: &str = "#!/bin/sh\necho \"some-name v$(cat \"$HOME/version\") (x)\"\n";

/// A machine with a harness of version 1.0.0 whose program lies at `real`.
fn lab(ssh: bool, kind: HarnessKind, real: &str) -> Lab {
    let lab = if ssh { Lab::ssh() } else { Lab::local() };
    for name in ["brew", "mise", "npm", "uv", "vp", "curl"] {
        lab.program(name, INSTALLER);
    }
    for (file, text) in [
        ("version", "1.0.0"),
        ("newest", "2.0.0"),
        ("after", "2.0.0"),
        ("plugin", ""),
    ] {
        lab.write(file, text);
    }
    if !real.is_empty() {
        let real = lab.home.join(real);
        support::fake_ssh::script_file(&real, HARNESS);
        symlink(real, lab.home.join("first").join(kind.binary())).unwrap();
    }
    lab
}

fn log(lab: &Lab) -> String {
    fs::read_to_string(lab.home.join("log")).unwrap_or_default()
}

#[tokio::test]
async fn updates_go_through_what_installed_it() {
    use HarnessKind::*;
    let cases = [
        (
            Codex,
            "opt/Caskroom/codex/1.0.0/bin/codex",
            "",
            "brew upgrade --cask codex",
        ),
        (
            OpenCode,
            "opt/Cellar/opencode-v2/1.0.0/bin/opencode",
            "",
            "brew upgrade --formula opencode-v2",
        ),
        (
            Pi,
            "opt/lib/node_modules/@earendil-works/pi-coding-agent/dist/cli.js",
            "",
            "npm install --global @earendil-works/pi-coding-agent@2.0.0",
        ),
        (
            Codex,
            ".local/share/mise/installs/codex/1.0.0/codex",
            "codex",
            "mise use --global codex@2.0.0",
        ),
        (
            Codex,
            ".local/share/mise/installs/node/26/lib/node_modules/@openai/codex/bin/codex.js",
            "node",
            "npm install --global @openai/codex@2.0.0",
        ),
        (
            Freehand,
            ".local/share/uv/tools/freehand-ai/bin/freehand",
            "",
            "uv tool install freehand-ai==2.0.0",
        ),
        (
            ClaudeCode,
            ".local/share/claude/versions/1.0.0",
            "",
            "claude install 2.0.0",
        ),
    ];
    for (i, (kind, real, plugin, command)) in cases.into_iter().enumerate() {
        for wanted in ["2.0.0", "latest"] {
            let lab = lab(i % 2 == 0, kind, real);
            lab.write("plugin", plugin);
            if kind == ClaudeCode {
                // It installs itself.
                let script = format!(
                    "{HARNESS}[ \"$1\" = install ] && {{\n{}\n}}\nexit 0",
                    &INSTALLER[10..]
                );
                support::fake_ssh::script_file(&lab.home.join(real), &script);
            }
            lab.manifest(&format!(
                "[harness.{}]\nversion = \"{wanted}\"",
                kind.binary()
            ));
            let prepared = lab.plan().await;
            assert_eq!(log(&lab), "", "planning ran something");
            let change = &prepared.plan.changes[0];
            assert_eq!(change.target, command);
            assert_eq!(change.diff.as_deref(), Some("- 1.0.0\n+ 2.0.0\n"));
            assert_eq!(errors(&lab.apply(prepared, false).await), [""; 0]);
            assert_eq!(log(&lab), format!("{command}\n"));
            let plan = lab.plan().await.plan;
            assert!(plan.changes.is_empty());
            let item = (Some(kind), Subject::Harness, kind.label().to_owned());
            assert_eq!(settled(&plan), [item]);
        }
    }
}

#[tokio::test]
async fn vite_plus_is_known_by_its_folder() {
    let lab = lab(false, HarnessKind::Pi, "");
    let bin = lab.home.join(".local/share/vite-plus/bin");
    support::fake_ssh::script_file(&bin.join("pi"), HARNESS);
    let mut lab = lab;
    let path = format!(
        "{}:{}/first:/usr/bin:/bin",
        bin.display(),
        lab.home.display()
    );
    lab.set_env("PATH", &path);
    lab.manifest("[harness.pi]\nversion = \"2.0.0\"");
    assert_eq!(errors(&lab.sync(false).await), [""; 0]);
    assert_eq!(
        log(&lab),
        "vp install --global @earendil-works/pi-coding-agent@2.0.0\n"
    );
}

#[tokio::test]
async fn what_hush_does_not_know_it_leaves_alone() {
    use HarnessKind::*;
    let uv = ".local/share/uv/tools/freehand-ai/bin/freehand";
    let cases = [
        // Copied there by hand, perhaps.
        (
            Codex,
            "bin/codex",
            "2.0.0",
            "hush cannot tell what installed",
        ),
        // A package of the same path but another name.
        (
            Codex,
            "opt/lib/node_modules/my-codex/cli.js",
            "2.0.0",
            "hush cannot tell what installed",
        ),
        (Freehand, uv, "2.0.0", "hush cannot tell what installed"),
        (
            Codex,
            "opt/Caskroom/codex/1/codex",
            "1.5.0",
            "Homebrew only has 2.0.0",
        ),
        (
            Antigravity,
            "",
            "2.0.0",
            "is not installed; name an `installer`",
        ),
    ];
    for (kind, real, wanted, note) in cases {
        let lab = lab(false, kind, real);
        // Built from a repository: no version names it.
        let receipt =
            "requirements = [{ name = \"freehand-ai\", git = \"https://example.com/x\" }]";
        put(
            &lab.home
                .join(".local/share/uv/tools/freehand-ai/uv-receipt.toml"),
            receipt,
        );
        lab.manifest(&format!(
            "[harness.{}]\nversion = \"{wanted}\"",
            kind.binary()
        ));
        let plan = lab.plan().await.plan;
        assert!(plan.changes.is_empty(), "{plan:#?}");
        assert!(plan.notes[0].contains(note), "{plan:#?}");
    }
    // Wanted as it is, or not at all: nothing to say.
    for version in ["version = \"1.0.0\"", ""] {
        let lab = lab(false, Codex, "bin/codex");
        lab.manifest(&format!("[harness.codex]\n{version}"));
        let plan = lab.plan().await.plan;
        assert!(
            plan.changes.is_empty() && plan.notes.is_empty(),
            "{plan:#?}"
        );
        let item = (Some(Codex), Subject::Harness, "Codex".into());
        assert_eq!(settled(&plan), [item]);
    }
}

#[tokio::test]
async fn a_running_harness_is_never_updated() {
    let mut lab = lab(false, HarnessKind::Codex, "opt/Caskroom/codex/1.0.0/codex");
    lab.manifest("[harness.codex]\nversion = \"latest\"");
    // Started after the plan was shown.
    let prepared = lab.plan().await;
    lab.running.insert(HarnessKind::Codex);
    let outcomes = lab.apply(prepared, true).await;
    assert_eq!(
        errors(&outcomes),
        ["harness/codex: It has a running session, so hush did not touch it."]
    );
    let plan = lab.plan().await.plan;
    assert!(plan.changes.is_empty());
    assert_eq!(
        plan.notes,
        ["Codex has a running session; 2.0.0 has to wait."]
    );
    assert_eq!(log(&lab), "");
}

#[tokio::test]
async fn an_update_that_changed_nothing_is_an_error() {
    let lab = lab(true, HarnessKind::Codex, "opt/Caskroom/codex/1.0.0/codex");
    lab.write("after", "1.0.0");
    lab.manifest("[harness.codex]\nversion = \"latest\"");
    let error = errors(&lab.sync(false).await).remove(0);
    assert!(error.contains("says 1.0.0 instead of 2.0.0"), "{error}");
    lab.program("brew", "#!/bin/sh\n[ $1 = info ] && echo '{\"casks\":[{\"version\":\"2.0.0\"}]}' && exit\necho 'Error: no token ghp_abcdefghijklmnop1234' >&2; exit 1\n");
    let error = errors(&lab.sync(false).await).remove(0);
    assert_eq!(
        error,
        "harness/codex: `brew upgrade --cask codex` failed: Error: no token (hidden)"
    );
    lab.program("brew", "#!/bin/sh\n[ $1 = info ] && echo '{\"casks\":[{\"version\":\"2.0.0\"}]}' && exit\nexit 3\n");
    let error = errors(&lab.sync(false).await).remove(0);
    assert!(error.ends_with("failed: it ended with code 3 and gave no reason"));
}

/// A missing harness is installed as the manifest says, and configured at once.
#[tokio::test]
async fn install_then_configure() {
    for ssh in [false, true] {
        let lab = lab(ssh, HarnessKind::Codex, "");
        let link = "ln -s \"$HOME/codex\" \"$HOME/first/codex\"";
        lab.program("npm", &format!("{INSTALLER}\n{link}\n"));
        support::fake_ssh::script_file(&lab.home.join("codex"), HARNESS);
        lab.manifest(
            "[harness.codex]\nversion = \"2.0.0\"\n[harness.codex.on.lab]\ninstaller = \"npm\"\n\
             [mcp.x]\ncommand = \"x\"",
        );
        assert_eq!(errors(&lab.sync(false).await), [""; 0]);
        assert_eq!(log(&lab), "npm install --global @openai/codex@2.0.0\n");
        assert_eq!(
            lab.read(".codex/config.toml"),
            "[mcp_servers.x]\ncommand = \"x\"\n"
        );
        assert!(lab.changes().await.is_empty());
    }
}

#[tokio::test]
async fn other_tools() {
    for ssh in [false, true] {
        let lab = lab(ssh, HarnessKind::Codex, "");
        let here = if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        let there = if cfg!(target_os = "macos") {
            "linux"
        } else {
            "macos"
        };
        let install = "npm grab \"rip grep\" && printf '#!/bin/sh\\necho rg 14.1.1' >first/rg && chmod +x first/rg";
        let manifest = |version: &str| {
            lab.manifest(&format!(
                "[tool.rg]\ncheck = \"rg --version\"\nversion = \"{version}\"\n\
                 install = {{ {here} = '''{install}''' }}\nupdate = \"npm renew\"\n\
                 [tool.never]\ncheck = \"never --version\"\ninstall = {{ {there} = \"x\" }}\n\
                 [tool.sh]\ncheck = \"true\"\ninstall = \"exit 1\"",
            ));
        };
        manifest("14.1");
        let prepared = lab.plan().await;
        assert_eq!(
            prepared.plan.notes,
            [format!(
                "`never` has no command for {here} in the manifest."
            )]
        );
        assert_eq!(prepared.plan.changes.len(), 1);
        assert_eq!(prepared.plan.changes[0].target, install);
        assert_eq!(errors(&lab.apply(prepared, false).await), [""; 0]);
        assert_eq!(log(&lab), "npm grab rip grep\n");
        let plan = lab.plan().await.plan;
        assert!(plan.changes.is_empty());
        let tool = |name: &str| (None, Subject::Tool, name.to_string());
        assert_eq!(settled(&plan), [tool("rg"), tool("sh")]);
        // 14.1 and 14.1.1 are the same request, 14.10 is another.
        manifest("14.10");
        let error = errors(&lab.sync(false).await).remove(0);
        assert!(error.contains("says 14.1.1 instead of 14.10"), "{error}");
        assert!(log(&lab).ends_with("npm renew\n"));
    }
}

/// What was found before a plan failed must not look like all there is.
#[tokio::test]
async fn a_failed_plan_lists_nothing() {
    let lab = Lab::local();
    lab.manifest("[tool.sh]\ncheck = \"true\"\ninstall = \"exit 1\"");
    assert_eq!(settled(&lab.plan().await.plan).len(), 1);
    lab.write(".local/state/hush/applied.json", "{ broken");
    lab.assert_sealed();
    let source = Source::load(&lab.config).unwrap();
    let id = MachineId::new();
    let plan = hush_sync::plan(&source, id, "lab", &lab.target, &lab.running).await;
    assert!(plan.plan.error.is_some());
    assert_eq!(settled(&plan.plan), []);
}
