//! The fleet page in the states that are hard to get by hand, and what it costs:
//!
//!     cargo run -p hush-app --features shots --example fleet -- <folder> [scene]
//!     cargo run -p hush-app --features shots --example fleet -- frames

use gpui_kit::{prelude::*, test::TestWindowExt as _, *};
use hush_app::{
    demo,
    fleet::FleetExt as _,
    nav::{self, Route},
    probe,
    shell::Shell,
    shot::Stage,
    theme::Appearance,
};
use hush_core::fleet::{CoreRequest, MachineLink};
use hush_net::client::View;
use hush_protocol::Request;
use rustix::time::{ClockId, clock_gettime};
use std::{path::PathBuf, time::Duration};

const WIDE: (f32, f32) = (1320., 860.);
const SMALL: (f32, f32) = (820., 520.);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first() else {
        eprintln!("usage: fleet frames | fleet <folder> [scene]");
        std::process::exit(2);
    };
    if first == "frames" {
        measure("three machines", demo::views());
        measure("twelve machines", demo::crowd());
        return;
    }
    let (dark, light) = (Appearance::Dark, Appearance::Light);
    let scenes = [
        ("fleet", WIDE, dark),
        ("fleet-light", WIDE, light),
        ("fleet-small", SMALL, dark),
        ("fleet-one", WIDE, dark),
        ("fleet-many", WIDE, dark),
        ("fleet-many-light", WIDE, light),
        ("fleet-many-small", SMALL, dark),
        ("fleet-many-all", (1320., 3300.), dark),
        ("fleet-empty", WIDE, dark),
        ("fleet-lost", WIDE, dark),
        ("fleet-claim", WIDE, dark),
        ("fleet-claim-light", WIDE, light),
        ("fleet-claim-refused", WIDE, dark),
        ("fleet-held", WIDE, dark),
        ("fleet-output", WIDE, dark),
        ("fleet-add", WIDE, dark),
        ("fleet-add-light", WIDE, light),
        ("fleet-add-ssh", WIDE, dark),
        ("fleet-add-refused", WIDE, dark),
        ("fleet-add-pair", SMALL, dark),
        ("fleet-menu", WIDE, dark),
        ("fleet-remove", WIDE, dark),
    ];
    for (name, size, appearance) in scenes {
        if args
            .get(1)
            .is_some_and(|wanted| !name.contains(wanted.as_str()))
        {
            continue;
        }
        shoot(name, size, appearance, &PathBuf::from(first));
    }
}

fn open(size: (f32, f32), appearance: Appearance, views: Vec<View>) -> Stage {
    let size = gpui_kit::size(px(size.0), px(size.1));
    let mut stage = Stage::open(size, appearance, |window, cx| {
        demo::install_views(views, cx);
        cx.new(|cx| Shell::new(window, cx))
    });
    // Two minutes, so that there is a history. On a page that costs little to draw.
    stage.act(|_, cx| {
        nav::go(Route::Usage, cx);
        demo::play(cx);
    });
    for _ in 0..2500 {
        stage.run(Duration::from_millis(50));
    }
    stage.act(|_, cx| nav::go(Route::Fleet, cx));
    stage
}

fn shoot(name: &str, size: (f32, f32), appearance: Appearance, folder: &std::path::Path) {
    let views = if name.contains("many") {
        demo::crowd()
    } else if name.contains("one") {
        one()
    } else if name.contains("empty") {
        let mut views = one();
        views[0].state.machines.clear();
        views
    } else if name.contains("lost") {
        let mut views = demo::views();
        // Only its own daemon knows basalt.
        views[0].state.machines.retain(|_, m| m.name != "basalt");
        views
    } else {
        demo::views()
    };
    let mut stage = open(size, appearance, views);
    let grid = |stage: &mut Stage, machine: &str| {
        let id = stage.read(|cx| {
            let fleet = cx.fleet();
            let known = fleet.machines().into_iter().find(|m| m.name == machine);
            known.expect("a demo machine").id
        });
        ElementId::from(("cores", id.as_uuid().as_u128() as u64))
    };
    let key = |stage: &mut Stage, what: &'static str, machine: &str| {
        let ElementId::NamedInteger(_, id) = grid(stage, machine) else {
            unreachable!()
        };
        ElementId::from((what, id))
    };
    let press = |stage: &mut Stage, keys: &str| {
        for key in keys.split(' ') {
            stage.act(|window, cx| window.press(key, cx));
        }
        stage.advance(Duration::from_millis(300));
    };
    match name.trim_end_matches("-light") {
        "fleet-claim" | "fleet-claim-refused" => {
            let id = grid(&mut stage, "basalt");
            stage.act(|window, cx| {
                let area = window.find(id).bounds();
                // The first free cores are the last efficiency cores.
                let at = |x: f32| area.origin + point(px(x), px(40.));
                window.drag(at(450.), at(640.), cx);
            });
            if name.ends_with("refused") {
                // Somebody else is quicker.
                stage.act(|_, cx| {
                    let claim = {
                        let fleet = cx.fleet();
                        let mut agents = fleet.agents();
                        let yara = agents.find(|a| a.persona.name == "Yara");
                        let yara = yara.expect("a demo agent");
                        let request = Request::ClaimCores {
                            agent: yara.id,
                            machine: yara.machine,
                            request: CoreRequest::Exact {
                                cores: [13].into_iter().collect(),
                            },
                            reason: None,
                        };
                        (yara.daemon, request)
                    };
                    cx.send(claim.0, claim.1);
                });
                stage.act(|window, cx| window.input("alma", cx));
                press(&mut stage, "enter");
            }
            stage.advance(Duration::from_millis(300));
        }
        "fleet-lost" => {
            stage.act(|_, cx| {
                let daemons = cx.daemons();
                let far = daemons.read(cx).list().last().expect("a paired daemon").id;
                let why = "basalt does not answer. Check that it is on and that hush runs there.";
                demo::lose(far, Some(why), cx);
            });
        }
        "fleet-held" => {
            let id = grid(&mut stage, "basalt");
            stage.act(|window, cx| window.click_at(id, point(px(80.), px(40.)), cx));
        }
        "fleet-output" => {
            let job = stage.read(|cx| {
                let fleet = cx.fleet();
                let running = fleet.jobs().find(|j| !j.state.is_over());
                running.expect("a running job").id
            });
            let id = ("job", job.as_uuid().as_u128() as u64);
            stage.act(|window, cx| window.click(id, cx));
        }
        "fleet-add" | "fleet-add-ssh" | "fleet-add-refused" | "fleet-add-pair" => {
            stage.act(|window, cx| window.click("add-machine", cx));
            stage.advance(Duration::from_millis(400));
            match name {
                "fleet-add-ssh" => stage.act(|window, cx| window.click(("peer", 1_usize), cx)),
                "fleet-add-pair" => stage.act(|window, cx| window.click(("peer", 0_usize), cx)),
                "fleet-add-refused" => {
                    stage.act(|window, cx| window.click("by-hand", cx));
                    stage.act(|window, cx| window.input("root@nimbus-2", cx));
                    press(&mut stage, "enter");
                }
                _ => {}
            }
        }
        "fleet-menu" | "fleet-remove" => {
            let id = key(&mut stage, "machine-menu", "cirrus");
            stage.act(|window, cx| window.click(id, cx));
            if name == "fleet-remove" {
                press(&mut stage, "up enter");
            }
        }
        _ => {}
    }
    stage.advance(Duration::from_millis(400));
    let out = folder.join(format!("{name}.png"));
    stage.save(&out).expect("the picture is saved");
    println!("{}", out.display());
}

/// A single Mac, as on the first day.
fn one() -> Vec<View> {
    let mut views = demo::views();
    views.truncate(1);
    let state = &mut views[0].state;
    state.machines.retain(|_, m| m.link == MachineLink::Local);
    let left: Vec<_> = state.machines.keys().copied().collect();
    state.leases.clear();
    state.jobs.retain(|_, j| left.contains(&j.machine));
    views
}

/// CPU time of the thread for each frame while every machine reports once a second and
/// levels ease. A real window does the same at 120 Hz, only while something moves.
fn measure(what: &str, views: Vec<View>) {
    let mut stage = open(WIDE, Appearance::Dark, views);
    stage.act(|_, cx| {
        cx.set_reduce_motion(false);
        demo::play(cx);
    });
    for _ in 0..40 {
        stage.run(Duration::from_millis(50));
    }
    let mut times = Vec::new();
    let count = |stage: &mut Stage| stage.read(|cx| probe::renders("fleet", cx));
    let grids = |stage: &mut Stage| stage.read(|cx| probe::renders("core_grid", cx));
    let grids_before = grids(&mut stage);
    let (seconds, step) = (20, Duration::from_nanos(8_333_333));
    for _ in 0..seconds * 120 {
        let before = count(&mut stage);
        let begun = cpu_time();
        stage.next_frame(step);
        let took = cpu_time() - begun;
        if count(&mut stage) > before {
            times.push(took);
        }
    }
    let grids = grids(&mut stage) - grids_before;
    times.sort();
    let at = |share: f32| times[(share * (times.len() - 1) as f32) as usize];
    println!(
        "{what}: {} frames and {} grids drawn a second, median {:.2?}, 95% {:.2?}, worst {:.2?}, \
         {:.1}% of one CPU",
        times.len() as u32 / seconds,
        grids as u32 / seconds,
        at(0.5),
        at(0.95),
        at(1.),
        times.iter().sum::<Duration>().as_secs_f32() / seconds as f32 * 100.
    );
}

fn cpu_time() -> Duration {
    clock_gettime(ClockId::ThreadCPUTime)
        .try_into()
        .expect("not negative")
}
