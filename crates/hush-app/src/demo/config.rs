//! The made-up manifest, what it would change, and the paired devices. The first daemon
//! has a manifest, the second has none yet.

use hush_core::{
    event::Event,
    fleet::{Machine, MachineLink},
    harness::HarnessKind,
    ids::MachineId,
    sync::{Run, Step, StepState},
    time::Timestamp,
};
use hush_net::client::View;
use hush_protocol::{
    Device, ErrorCode, Failure, Request, Response,
    sync::{
        Action, Change, ChangeId, Configuration, Conflict, MachinePlan, Plan, Settled, Subject,
    },
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

const MANIFEST: &str = r#"# What every machine should have.
version = 1

[machines.cirrus]
tags = ["worker"]

[harness.claude]
version = "latest"

[harness.codex]
version = "1.12.0"
targets = ["!worker"]

[mcp.docs]
command = "docs-server"
args = ["--stdio"]

[mcp.issues]
url = "https://issues.example.com/mcp"
headers = { Authorization = { bearer = "ISSUES_TOKEN" } }
harnesses = ["claude", "codex"]

[tool.ripgrep]
check = "rg --version"
install = { macos = "brew install ripgrep", linux = "sudo apt-get install -y ripgrep" }

[tool.just]
check = "just --version"
version = "1.43"
install = { macos = "brew install just", linux = "cargo install just" }
update = { macos = "brew upgrade just" }

[skills]
include = ["*"]

[instructions]
file = "AGENTS.md"
"#;

const IMPORTED: &str = r#"version = 1

[harness.claude]
version = "3.3.8"

[harness.codex]
version = "1.12.0"
"#;

#[derive(Default)]
struct Desk {
    /// The machine it is on.
    home: String,
    toml: String,
    saves: u32,
    plans: u32,
    /// The machines in the newest plan.
    asked: Vec<MachineId>,
    applied: BTreeSet<(MachineId, ChangeId)>,
    revoked: BTreeSet<String>,
}

thread_local! {
    static DESKS: RefCell<BTreeMap<MachineId, Desk>> = RefCell::default();
}

/// Forget what was changed, as when the demo starts anew.
pub(super) fn reset() {
    DESKS.with_borrow_mut(BTreeMap::clear);
}

/// Answers what is about the manifest or devices, and says what happened to machines.
pub(super) fn answer(view: &View, request: Request) -> (Result<Response, Failure>, Vec<Event>) {
    let home = view.daemon.as_ref().expect("a demo daemon").machine;
    DESKS.with_borrow_mut(|desks| {
        let desk = desks.entry(home).or_insert_with(|| Desk {
            home: name_of(view, home).into(),
            toml: match name_of(view, home) {
                "juniper" => MANIFEST.into(),
                _ => String::new(),
            },
            ..Desk::default()
        });
        let mut events = Vec::new();
        let answer = desk.answer(view, home, request, &mut events);
        (answer, events)
    })
}

impl Desk {
    fn revision(&self) -> String {
        match self.toml.is_empty() {
            true => String::new(),
            false => format!("demo-{}", self.saves),
        }
    }

    fn manifest(&self) -> Response {
        Response::Manifest {
            toml: self.toml.clone(),
            revision: self.revision(),
        }
    }

    fn answer(
        &mut self,
        view: &View,
        home: MachineId,
        request: Request,
        events: &mut Vec<Event>,
    ) -> Result<Response, Failure> {
        let name = name_of(view, home);
        Ok(match request {
            Request::GetManifest => self.manifest(),
            Request::SetManifest { toml, base } => {
                if base.is_some_and(|base| base != self.revision()) {
                    let why = "The configuration changed meanwhile. Look at it again.";
                    return Err(Failure::new(ErrorCode::Conflict, why));
                }
                hush_sync::Manifest::parse(&toml)
                    .map_err(|e| Failure::new(ErrorCode::Invalid, e.to_string()))?;
                self.toml = toml;
                self.saves += 1;
                self.manifest()
            }
            Request::ImportManifest { .. } => {
                if !self.toml.is_empty() {
                    let why = "There is a manifest already.";
                    return Err(Failure::new(ErrorCode::Conflict, why));
                }
                self.toml = IMPORTED.into();
                self.saves += 1;
                Response::Imported {
                    notes: vec![
                        "The key of server `issues` stays on the machine. Set `ISSUES_TOKEN` where \
                         it is needed."
                            .into(),
                    ],
                }
            }
            Request::GetConfiguration => Response::Configuration(Configuration {
                manifest: self.toml.clone(),
                instructions: Some("Write plainly. Run the tests before you say it works.".into()),
                skills: vec![],
            }),
            Request::PlanSync {
                machines,
                configuration,
            } => {
                if configuration.is_none() && self.toml.is_empty() {
                    let why =
                        "There is no configuration yet. Import one from a machine or write it.";
                    return Err(Failure::new(ErrorCode::NotFound, why));
                }
                self.plans += 1;
                // Those with a daemon of their own are left to that.
                let linked = |m: &&Machine| !matches!(m.link, MachineLink::Daemon { .. });
                let all = view.state.machines.values().filter(linked).map(|m| m.id);
                self.asked = match machines.is_empty() {
                    true => all.collect(),
                    false => machines,
                };
                Response::SyncPlan(self.plan(view))
            }
            Request::ApplySync { plan, picked } => {
                let known = self.plan(view);
                if known.id != plan {
                    let why = "There is a newer plan. Look at that one first.";
                    return Err(Failure::new(ErrorCode::Outdated, why));
                }
                self.plans += 1;
                let mut steps = Vec::new();
                for part in known.machines {
                    let machine = part.machine;
                    let is_picked = |change: &Change| {
                        picked
                            .iter()
                            .any(|p| (p.machine, &p.change) == (machine, &change.id))
                    };
                    for change in part.changes {
                        let state = if change.conflict.is_some() && !is_picked(&change) {
                            let reason = "You left this as it is.".into();
                            StepState::Skipped { reason }
                        } else if change.id == "tool/ripgrep" {
                            let target = &change.target;
                            let reason = format!("`{target}` failed: sudo: a password is required");
                            StepState::Failed { reason }
                        } else {
                            self.applied.insert((machine, change.id.clone()));
                            events.extend(updated(&view.state.machines[&machine], &change));
                            StepState::Done
                        };
                        steps.push(Step {
                            machine,
                            change: change.id,
                            harness: change.harness,
                            subject: change.subject,
                            action: change.action,
                            name: change.name,
                            target: change.target,
                            state,
                        });
                    }
                }
                let now = Timestamp::now();
                let run = Run {
                    plan,
                    started_at: now,
                    ended_at: Some(now),
                    interrupted: false,
                    steps,
                };
                events.push(Event::Sync { run });
                Response::Done
            }
            Request::ListDevices => {
                let ago = |hours: i64| Timestamp(Timestamp::now().0 - hours * 3_600_000);
                let device = |id: &str, name: &str, paired, seen, connected| Device {
                    id: id.into(),
                    name: name.into(),
                    paired_at: ago(paired),
                    last_seen: Some(seen),
                    connected,
                };
                let mut devices = vec![
                    device("d1", "Robin's phone", 24 * 19, ago(0), true),
                    device("d2", "basalt", 24 * 5, ago(7), false),
                ];
                devices.retain(|d| d.name != name && !self.revoked.contains(&d.id));
                Response::Devices { devices }
            }
            Request::RevokeDevice { device } => {
                self.revoked.insert(device);
                Response::Done
            }
            Request::Unpair => Response::Done,
            Request::CreatePairingCode => Response::PairingCode {
                code: "DEMO-2345".into(),
                url: format!("hush://{name}.demo-tailnet.example:7717?code=DEMO-2345"),
                expires_in_secs: 600,
            },
            _ => Response::Done,
        })
    }

    fn plan(&self, view: &View) -> Plan {
        let part = |machine: &Machine| {
            let (mut changes, mut settled, notes) = lay_out(&machine.name);
            changes.retain(|change| {
                let done = self.applied.contains(&(machine.id, change.id.clone()));
                if done && change.action != Action::Remove {
                    settled.push(Settled {
                        harness: change.harness,
                        subject: change.subject,
                        name: change.name.clone(),
                    });
                }
                !done
            });
            MachinePlan {
                machine: machine.id,
                changes,
                error: None,
                notes: notes.iter().map(|note| (*note).into()).collect(),
                settled,
            }
        };
        let machines = self
            .asked
            .iter()
            .filter_map(|id| view.state.machines.get(id));
        Plan {
            id: format!("demo-{}-{}", self.home, self.plans),
            machines: machines.map(part).collect(),
        }
    }
}

fn name_of(view: &View, machine: MachineId) -> &str {
    let machine = view.state.machines.get(&machine);
    machine.map_or("", |machine| &machine.name)
}

/// A harness that was updated says so.
fn updated(machine: &Machine, change: &Change) -> Option<Event> {
    let mut machine = machine.clone();
    let mut harnesses = machine.harnesses.iter_mut();
    let harness = harnesses.find(|h| Some(h.kind) == change.harness)?;
    if change.subject != Subject::Harness {
        return None;
    }
    let mut lines = change.diff.as_deref()?.lines();
    harness.version = Some(lines.find_map(|line| line.strip_prefix("+ "))?.into());
    Some(Event::Machine { machine })
}

const CLAUDE: Option<HarnessKind> = Some(HarnessKind::ClaudeCode);
const CODEX: Option<HarnessKind> = Some(HarnessKind::Codex);

type Layout = (Vec<Change>, Vec<Settled>, &'static [&'static str]);

fn lay_out(machine: &str) -> Layout {
    let change =
        |id: &str, harness, subject, action, name: &str, target: &str, diff: &str| Change {
            id: id.into(),
            harness,
            subject,
            action,
            name: name.into(),
            target: target.into(),
            diff: Some(diff.into()),
            drifted: false,
            conflict: None,
            note: None,
        };
    let settled = |items: &[(Option<HarnessKind>, Subject, &str)]| -> Vec<Settled> {
        let item = |(harness, subject, name): &(_, _, &str)| Settled {
            harness: *harness,
            subject: *subject,
            name: (*name).into(),
        };
        items.iter().map(item).collect()
    };
    use Subject::{Harness, Instructions, McpServer, Skill, Tool};
    match machine {
        "juniper" => (
            vec![
                change(
                    "tool/just",
                    None,
                    Tool,
                    Action::Update,
                    "just",
                    "brew upgrade just",
                    "- 1.42.4\n+ 1.43\n",
                ),
                change(
                    "skill/release-notes",
                    None,
                    Skill,
                    Action::Change,
                    "release-notes",
                    "~/.agents/skills/release-notes",
                    "  SKILL.md\n  ---\n  name: release-notes\n- description: Writes release notes.\n\
                     + description: Writes release notes from merged pull requests.\n  ---\n",
                ),
                Change {
                    drifted: true,
                    conflict: Some(Conflict::Edited),
                    ..change(
                        "mcp/codex/issues",
                        CODEX,
                        McpServer,
                        Action::Change,
                        "issues",
                        "~/.codex/config.toml",
                        "  [mcp_servers.issues]\n- url = \"http://localhost:4100/mcp\"\n\
                         + url = \"https://issues.example.com/mcp\"\n  bearer_token_env_var = \
                         \"ISSUES_TOKEN\"\n",
                    )
                },
            ],
            settled(&[
                (CLAUDE, Harness, "Claude Code"),
                (CODEX, Harness, "Codex"),
                (None, Skill, "commit-messages"),
                (None, Skill, "review-checklist"),
                (CLAUDE, McpServer, "docs"),
                (CODEX, McpServer, "docs"),
                (CLAUDE, McpServer, "issues"),
                (None, Tool, "ripgrep"),
                (CLAUDE, Instructions, "Instructions"),
                (CODEX, Instructions, "Instructions"),
            ]),
            &["OpenCode reads Claude Code's instructions."],
        ),
        "basalt" => (
            vec![
                Change {
                    note: Some("Sessions that run now keep the old version until they end.".into()),
                    ..change(
                        "harness/claude_code",
                        CLAUDE,
                        Harness,
                        Action::Update,
                        "Claude Code",
                        "claude update",
                        "- 3.3.8\n+ 3.4.1\n",
                    )
                },
                change(
                    "tool/just",
                    None,
                    Tool,
                    Action::Install,
                    "just",
                    "cargo install just",
                    "+ 1.43\n",
                ),
                change(
                    "skill/release-notes",
                    None,
                    Skill,
                    Action::Create,
                    "release-notes",
                    "~/.agents/skills/release-notes",
                    "+ SKILL.md\n+ ---\n+ name: release-notes\n\
                     + description: Writes release notes from merged pull requests.\n+ ---\n",
                ),
                Change {
                    drifted: true,
                    conflict: Some(Conflict::Removed),
                    ..change(
                        "skill/review-checklist",
                        None,
                        Skill,
                        Action::Create,
                        "review-checklist",
                        "~/.agents/skills/review-checklist",
                        "+ SKILL.md\n+ ---\n+ name: review-checklist\n\
                         + description: What to look at before approving.\n+ ---\n",
                    )
                },
                change(
                    "mcp/claude_code/docs",
                    CLAUDE,
                    McpServer,
                    Action::Create,
                    "docs",
                    "~/.claude.json",
                    "+ command: docs-server\n+ args: --stdio\n",
                ),
                change(
                    "mcp/codex/docs",
                    CODEX,
                    McpServer,
                    Action::Create,
                    "docs",
                    "~/.codex/config.toml",
                    "+ [mcp_servers.docs]\n+ command = \"docs-server\"\n+ args = [\"--stdio\"]\n",
                ),
                change(
                    "mcp/claude_code/old-search",
                    CLAUDE,
                    McpServer,
                    Action::Remove,
                    "old-search",
                    "~/.claude.json",
                    "- command: old-search\n",
                ),
                Change {
                    conflict: Some(Conflict::Existing),
                    ..change(
                        "instructions/codex",
                        CODEX,
                        Instructions,
                        Action::Change,
                        "Instructions",
                        "~/.codex/AGENTS.md",
                        "- Use tabs.\n+ Write plainly. Run the tests before you say it works.\n",
                    )
                },
            ],
            settled(&[
                (CODEX, Harness, "Codex"),
                (None, Skill, "commit-messages"),
                (CLAUDE, McpServer, "issues"),
                (CODEX, McpServer, "issues"),
                (None, Tool, "ripgrep"),
                (CLAUDE, Instructions, "Instructions"),
            ]),
            &["`ISSUES_TOKEN` is not set here; server `issues` needs it."],
        ),
        _ => (
            vec![change(
                "tool/ripgrep",
                None,
                Tool,
                Action::Install,
                "ripgrep",
                "sudo apt-get install -y ripgrep",
                "+ installed\n",
            )],
            settled(&[(None, Tool, "just")]),
            &["No harness is installed here."],
        ),
    }
}
