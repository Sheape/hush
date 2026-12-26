//! Every state of the config and settings pages as a picture, to be looked at:
//!
//!     cargo run -p hush-app --features shots --example config -- <folder>

#[path = "../tests/config/daemon.rs"]
mod daemon;

use daemon::{Scripted, TOML, begun, refuse, usual};
use gpui_kit::{AppContext as _, Pixels, Size, px, size, test::TestWindowExt as _};
use hush_app::{
    config::model,
    demo,
    fleet::FleetExt as _,
    nav::{self, Route},
    shell::Shell,
    shot::Stage,
    theme::Appearance,
};
use hush_core::{
    fleet::{Machine, MachineLink},
    ids::MachineId,
    state::State,
    sync::StepState,
    time::Timestamp,
};
use hush_net::server::Answer;
use hush_protocol::{ErrorCode, Request, sync::*};
use std::{path::PathBuf, sync::Arc, time::Duration};

const LARGE: Size<Pixels> = size(px(1320.), px(860.));
const SMALL: Size<Pixels> = size(px(820.), px(520.));

fn save(stage: &mut Stage, name: &str) {
    let dir = std::env::args().nth(1).expect("a folder for the pictures");
    std::fs::create_dir_all(&dir).unwrap();
    stage
        .save(PathBuf::from(dir).join(format!("{name}.png")))
        .unwrap();
}

fn page(route: &str, wanted: Size<Pixels>, light: bool) -> Stage {
    let appearance = if light {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    let route = route.to_owned();
    let mut stage = Stage::open(wanted, appearance, |window, cx| {
        cx.new(|cx| Shell::new(window, cx))
    });
    stage.act(|_, cx| {
        let route = demo::route(&route, cx).expect("a demo page");
        nav::go(route, cx);
    });
    stage.settle();
    stage
}

fn click(stage: &mut Stage, id: &'static str) {
    stage.act(|window, cx| window.click(id, cx));
    stage.settle();
}

fn section(stage: &mut Stage, at: usize) {
    stage.act(|window, cx| window.within("settings-tabs").click(at, cx));
    stage.settle();
}

/// For real answers over a real socket.
fn wait(stage: &mut Stage) {
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(5));
        stage.run(Duration::from_millis(20));
    }
    stage.settle();
}

fn never(request: &Request, plan: &Plan, is: fn(&Request) -> bool) -> Option<Answer> {
    if is(request) {
        return None;
    }
    usual(request, TOML, plan)
}

/// The daemon of a scripted server, instead of the demo.
fn served(
    plan: Plan,
    machine: MachineId,
    state: State,
    script: fn(&Request, &Plan) -> Option<Answer>,
) -> (Scripted, Stage) {
    let server = Scripted::new(machine, state, move |request| script(request, &plan));
    let server = Arc::new(server);
    let shared = server.clone();
    let mut stage = Stage::open(LARGE, Appearance::Dark, move |window, cx| {
        shared.connect(cx);
        nav::go(Route::Config, cx);
        cx.new(|cx| Shell::new(window, cx))
    });
    wait(&mut stage);
    (Arc::into_inner(server).unwrap(), stage)
}

/// Many machines with long names, one out of reach, and a lot of everything.
fn crowd() -> (Plan, MachineId, State) {
    let view = demo::views().remove(0);
    let own = view.daemon.as_ref().unwrap().machine;
    let mut state = view.state;
    let machines: Vec<_> = state.machines.values().cloned().collect();
    let mut plan = Plan {
        id: "crowd".into(),
        machines: vec![],
    };
    let names = [
        "the-old-workstation-under-the-stairs.example-tailnet.example",
        "granite",
        "nimbus-2",
        "nimbus-3",
        "nimbus-4",
        "tide",
    ];
    for (at, name) in names.into_iter().enumerate() {
        let mut machine = machines[at % machines.len()].clone();
        machine.id = MachineId::new();
        machine.name = name.into();
        machine.link = MachineLink::Ssh {
            destination: name.into(),
            port: None,
        };
        state.machines.insert(machine.id, machine);
    }
    // One has a daemon of its own that the app does not know.
    let linked = |m: &&Machine| !matches!(m.link, MachineLink::Daemon { .. });
    let machines = state.machines.values().filter(linked);
    for (at, machine) in machines.enumerate() {
        let mut part = MachinePlan {
            machine: machine.id,
            changes: vec![],
            error: (at == 5).then(|| "ssh: connect to host nimbus-2 port 22: timed out".into()),
            notes: vec!["`ISSUES_TOKEN` is not set here; server `issues` needs it.".into()],
            settled: vec![],
        };
        for skill in 0..40 * usize::from(at != 5) {
            let name = match skill {
                7 => "a-skill-whose-name-goes-on-for-longer-than-anyone-would-like".to_owned(),
                n => format!("skill-{n:02}"),
            };
            if (skill + at) % 9 != 0 {
                part.settled.push(Settled {
                    harness: None,
                    subject: Subject::Skill,
                    name,
                });
                continue;
            }
            part.changes.push(Change {
                id: format!("skill/{name}"),
                harness: None,
                subject: Subject::Skill,
                action: [Action::Create, Action::Change, Action::Remove][skill % 3],
                target: format!("~/.agents/skills/{name}"),
                name,
                diff: Some("- One line.\n+ Another line.\n".into()),
                drifted: false,
                conflict: (skill % 5 == 0).then_some(Conflict::Existing),
                note: None,
            });
        }
        plan.machines.push(part);
    }
    (plan, own, state)
}

fn all_agree() -> (Plan, MachineId, State) {
    let (mut plan, own, mut state) = crowd();
    state.machines.retain(|id, _| *id == own);
    plan.machines.retain(|part| part.machine == own);
    for part in &mut plan.machines {
        part.notes.clear();
        part.changes.clear();
        part.settled.truncate(3);
    }
    (plan, own, state)
}

fn main() {
    for (suffix, wanted, light) in [
        ("", LARGE, false),
        ("-light", LARGE, true),
        ("-small", SMALL, false),
    ] {
        let name = |what: &str| format!("{what}{suffix}");
        let mut stage = page("config", wanted, light);
        save(&mut stage, &name("config"));
        // A conflict open, and taken.
        if wanted == LARGE {
            click(&mut stage, "cell-McpServer-issues-0");
            click(&mut stage, "pick-0-mcp/codex/issues");
            save(&mut stage, &name("config-changes"));
        }
        stage.act(|window, cx| window.press("secondary-enter", cx));
        stage.settle();
        save(&mut stage, &name("config-ask"));
        click(&mut stage, "ok");
        stage.advance(Duration::from_secs(1));
        save(&mut stage, &name("config-report"));

        let mut stage = page("settings", wanted, light);
        save(&mut stage, &name("settings"));
        click(&mut stage, "pair-0");
        save(&mut stage, &name("settings-pair"));
        section(&mut stage, 1);
        let harness = if wanted == LARGE {
            "harness-2-pi"
        } else {
            "harness-0-claude_code"
        };
        click(&mut stage, harness);
        save(&mut stage, &name("settings-harnesses"));
        for (at, what) in [(2, "appearance"), (3, "notifications"), (4, "about")] {
            section(&mut stage, at);
            save(&mut stage, &name(&format!("settings-{what}")));
        }
    }

    let mut stage = page("config", LARGE, false);
    stage.act(|_, cx| {
        let other = cx.daemons().read(cx).list()[1].id;
        model::get(cx).update(cx, |config, cx| config.move_home(other, cx));
    });
    stage.settle();
    save(&mut stage, "config-first");
    click(&mut stage, "start-example");
    stage.advance(Duration::from_secs(1));
    save(&mut stage, "config-example");
    stage.act(|_, cx| {
        model::get(cx).update(cx, |config, cx| {
            let wrong = format!("{}\n[harnes.pi]\nversion = 1\n", config.draft);
            config.write(wrong, cx);
        });
    });
    stage.advance(Duration::from_secs(1));
    save(&mut stage, "config-mistake");

    let (plan, own, state) = crowd();
    let (server, mut stage) = served(plan.clone(), own, state.clone(), |request, plan| {
        never(request, plan, |r| matches!(r, Request::ApplySync { .. }))
    });
    save(&mut stage, "config-crowd");
    stage.act(|window, cx| window.press("secondary-enter", cx));
    stage.settle();
    save(&mut stage, "config-crowd-ask");
    click(&mut stage, "ok");
    wait(&mut stage);
    // The first machines are ahead of the others, and one change failed.
    let mut run = begun(&plan, &[]);
    let open = run.steps.iter_mut().filter(|step| !step.state.is_over());
    for (at, step) in open.enumerate() {
        step.state = match at {
            2 => StepState::Failed {
                reason: "~/.agents/skills: Permission denied".into(),
            },
            0..5 => StepState::Done,
            5 | 8 => StepState::Running,
            _ => StepState::Waiting,
        };
    }
    server.set_run(run.clone());
    wait(&mut stage);
    save(&mut stage, "config-applying");
    // The daemon stops there, and says so when it is back.
    for step in &mut run.steps {
        step.state = match step.state.clone() {
            StepState::Running => StepState::Failed {
                reason: "hush stopped while it made this change.".into(),
            },
            StepState::Waiting => StepState::Skipped {
                reason: "hush stopped before it came to this.".into(),
            },
            state => state,
        };
    }
    run.interrupted = true;
    run.ended_at = Some(Timestamp::now());
    server.set_run(run);
    wait(&mut stage);
    save(&mut stage, "config-interrupted");
    let refused = |request: &Request, plan: &Plan| match request {
        Request::ApplySync { .. } => refuse(ErrorCode::Failed, "The disk is full."),
        _ => usual(request, TOML, plan),
    };
    let (_server, mut stage) = served(plan.clone(), own, state.clone(), refused);
    stage.act(|window, cx| window.press("secondary-enter", cx));
    stage.settle();
    click(&mut stage, "ok");
    wait(&mut stage);
    save(&mut stage, "config-refused");
    let (_server, mut stage) = served(plan, own, state, |request, plan| {
        never(request, plan, |r| matches!(r, Request::PlanSync { .. }))
    });
    save(&mut stage, "config-checking");
    let (plan, own, state) = all_agree();
    let (_server, mut stage) = served(plan, own, state, |request, plan| usual(request, TOML, plan));
    save(&mut stage, "config-agrees");
}
