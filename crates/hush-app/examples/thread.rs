//! Threads in the states that are hard to get by hand, and what a long one costs:
//!
//!     cargo run -p hush-app --features shots --example thread -- <folder> [scene]
//!     cargo run -p hush-app --features shots --example thread -- frames [items]

use gpui_kit::{prelude::*, test::TestWindowExt as _, *};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route, Spot},
    probe,
    shell::Shell,
    shot::Stage,
    theme::Appearance,
};
use hush_core::{
    agent::*,
    ids::*,
    orchestration::{Task, TaskState},
    project::Link,
    state::State,
    time::Timestamp,
    transcript::*,
    usage::ContextUse,
};
use hush_net::client::View;
use rustix::time::{ClockId, clock_gettime};
use std::{path::Path, time::Duration};
use uuid::Uuid;

const WIDE: (f32, f32) = (1320., 860.);
/// That of the prototype.
const ROOMY: (f32, f32) = (1440., 900.);
const SMALL: (f32, f32) = (820., 520.);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first() else {
        eprintln!("usage: thread frames [items] | thread <folder> [scene]");
        std::process::exit(2);
    };
    if first == "frames" {
        let items = args.get(1).map_or(5_000, |n| n.parse().expect("a number"));
        return measure(items);
    }
    let (dark, light) = (Appearance::Dark, Appearance::Light);
    // The page, what is different about it, and what is done there.
    let scenes = [
        ("thread", "thread", WIDE, dark),
        ("thread-light", "thread", WIDE, light),
        ("thread-small", "thread", SMALL, dark),
        ("thread-top", "thread", WIDE, dark),
        ("thread-top-light", "thread", WIDE, light),
        ("thread-tool", "thread", WIDE, dark),
        ("thread-tool-light", "thread", WIDE, light),
        ("thread-one-agent", "thread", WIDE, dark),
        ("thread-link", "thread", WIDE, dark),
        ("thread-face", "thread", WIDE, dark),
        ("thread-stop", "thread", WIDE, dark),
        ("thread-title", "thread", WIDE, dark),
        ("thread-pick", "thread", WIDE, dark),
        ("thread-pick-light", "thread", WIDE, light),
        ("thread-map", "thread", ROOMY, dark),
        ("thread-map-light", "thread", ROOMY, light),
        ("thread-map-small", "thread", SMALL, dark),
        ("thread-card", "team", ROOMY, dark),
        ("thread-card-light", "team", ROOMY, light),
        ("thread-page", "thread", ROOMY, dark),
        ("thread-talk", "solo", ROOMY, dark),
        ("solo", "solo", WIDE, dark),
        ("solo-light", "solo", WIDE, light),
        ("lanes", "lanes", WIDE, dark),
        ("lanes-light", "lanes", WIDE, light),
        ("lanes-small", "lanes", SMALL, dark),
        ("team", "team", WIDE, dark),
        ("team-light", "team", WIDE, light),
        ("team-small", "team", SMALL, dark),
        ("pipeline", "pipeline", WIDE, dark),
        ("review", "review", WIDE, dark),
        ("busy", "busy", WIDE, dark),
        ("busy-light", "busy", WIDE, light),
        ("full", "team", WIDE, dark),
        ("full-map", "team", ROOMY, dark),
        ("full-light", "team", WIDE, light),
        ("handoff", "thread", ROOMY, dark),
        ("handoff-light", "thread", ROOMY, light),
        ("handoff-small", "thread", (820., 860.), dark),
        ("handoff-team", "team", ROOMY, dark),
        ("handoff-chat", "thread", ROOMY, dark),
        ("handoff-chat-light", "thread", ROOMY, light),
        ("handoff-map", "thread", ROOMY, dark),
        ("handoff-map-light", "thread", ROOMY, light),
        ("full-small", "team", SMALL, dark),
        ("failed", "solo", WIDE, dark),
        ("empty", "solo", WIDE, dark),
        ("loading", "solo", WIDE, dark),
        ("gone", "solo", WIDE, dark),
        ("offline", "solo", WIDE, dark),
        ("offline-loaded", "solo", WIDE, dark),
    ];
    for (name, page, size, look) in scenes {
        if args
            .get(1)
            .is_some_and(|wanted| !name.contains(wanted.as_str()))
        {
            continue;
        }
        shoot(name, page, size, look, Path::new(first));
    }
}

/// `change` gets the daemons, the local one first, and the thread shown on `page`.
fn open(
    page: &'static str,
    size: (f32, f32),
    look: Appearance,
    change: impl FnOnce(&mut [View], ThreadId) + 'static,
) -> Stage {
    let size = gpui_kit::size(px(size.0), px(size.1));
    let mut stage = Stage::open(size, look, move |window, cx| {
        let route = demo::route(page, cx).expect("a demo page");
        let Route::Thread(thread) = route else {
            panic!("a demo thread");
        };
        let mut views = demo::views();
        change(&mut views, thread);
        demo::install_views(views, cx);
        nav::go(route, cx);
        cx.new(|cx| Shell::new(window, cx))
    });
    stage.advance(Duration::from_millis(300));
    stage
}

fn shoot(name: &str, page: &'static str, size: (f32, f32), look: Appearance, folder: &Path) {
    let case = name.trim_end_matches("-light").trim_end_matches("-small");
    let case = case.to_string();
    let mut stage = open(page, size, look, move |views, thread| {
        let state = &mut views[0].state;
        match case.as_str() {
            "full" | "full-map" => fill(state, thread),
            "failed" => fail(state, thread),
            "empty" => drop(state.transcripts.insert(thread, Default::default())),
            "loading" => drop(state.transcripts.remove(&thread)),
            "gone" => drop(state.threads.remove(&thread)),
            // Never opened before its machine went away.
            "offline" => views[1].state.transcripts.clear(),
            _ => {}
        }
    });
    let scroll = |stage: &mut Stage, by: f32| {
        stage.act(|window, cx| {
            let delta = ScrollDelta::Pixels(point(px(0.), px(by)));
            window.scroll("transcript", delta, cx);
        });
        stage.advance(Duration::from_millis(300));
    };
    match name.trim_end_matches("-light") {
        "thread-top" => scroll(&mut stage, 100_000.),
        "thread-tool" => {
            let (thread, edit) = stage.read(|cx| {
                let Route::Thread(thread) = nav::current(cx) else {
                    unreachable!()
                };
                let fleet = cx.fleet();
                let items = &fleet.transcript(thread).expect("loaded").items;
                let call = items
                    .iter()
                    .find(|item| matches!(&item.body, ItemBody::Tool(call) if call.diff.is_some()));
                (thread, call.expect("an edit").id)
            });
            // As from a search. It unfolds the run around it and marks it.
            stage.act(|_, cx| nav::go_to(thread, Spot::Item(edit), cx));
            let id = (ElementId::from("tool"), edit.to_string());
            stage.act(|window, cx| window.click(id, cx));
        }
        "thread-one-agent" => stage.act(|window, cx| window.press("secondary-alt-right", cx)),
        "thread-link" => stage.act(|window, cx| {
            window.press("secondary-alt-l", cx);
        }),
        "thread-face" => {
            stage.act(|window, cx| window.press("secondary-alt-right", cx));
            stage.act(|window, cx| window.click("edit-agent", cx));
        }
        "thread-stop" => stage.act(|window, cx| window.press("secondary-.", cx)),
        "thread-pick" => {
            stage.act(|window, cx| window.press("secondary-alt-c", cx));
            stage.act(|window, cx| window.press("up", cx));
        }
        "offline" | "offline-loaded" => stage.act(|_, cx| {
            let there = {
                let fleet = cx.fleet();
                let there = fleet.threads().find(|t| t.daemon != DaemonId::LOCAL);
                there.map(|t| (t.daemon, t.id))
            };
            let (away, thread) = there.expect("the Linux box has threads");
            demo::lose(away, Some("The connection was closed."), cx);
            nav::go(Route::Thread(thread), cx);
        }),
        "thread-map" | "thread-map-small" | "full-map" => {
            stage.act(|window, cx| window.press("alt-2", cx));
        }
        "thread-page" => stage.act(|window, cx| window.press("alt-3", cx)),
        "thread-card" => {
            stage.act(|window, cx| window.press("alt-2", cx));
            stage.act(|window, cx| window.press("secondary-alt-right", cx));
        }
        "thread-talk" => {
            let said = stage.read(|cx| {
                let Route::Thread(thread) = nav::current(cx) else {
                    unreachable!()
                };
                let fleet = cx.fleet();
                let items = fleet.transcript(thread).expect("loaded").items.iter().rev();
                let mut said = items.filter(|item| matches!(item.body, ItemBody::Text { .. }));
                said.find(|item| !item.streaming).expect("an answer").id
            });
            for (part, reaction) in [("add-reaction", Some(1_usize)), ("reply", None)] {
                let id = (ElementId::from(part), said.to_string());
                stage.act(|window, cx| window.click(id, cx));
                stage.advance(Duration::from_millis(300));
                if let Some(at) = reaction {
                    stage.act(|window, cx| window.click(("reaction", at), cx));
                }
            }
            stage.act(|window, cx| window.input("Which test covers that?", cx));
            stage.act(|window, cx| window.press("enter", cx));
        }
        "handoff" | "handoff-small" => {
            if size.0 < 1000. {
                stage.act(|window, cx| window.press("secondary-alt-b", cx));
            }
            stage.act(|window, cx| window.click(("helper", 0_usize), cx));
            stage.advance(Duration::from_millis(300));
            let task = "Measure the upload on the old laptop, before and after.";
            stage.act(|window, cx| window.input(task, cx));
        }
        "handoff-team" => {
            stage.act(|window, cx| window.press("alt-2", cx));
            stage.advance(Duration::from_millis(300));
            let agents = agents_shown(&mut stage);
            carry(
                &mut stage,
                row(agents[3]),
                ElementId::Uuid(agents[1].as_uuid()),
            );
            stage.act(|window, cx| {
                let at = window.mouse_position();
                window.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: at,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                )
            });
        }
        "handoff-chat" => {
            let agents = agents_shown(&mut stage);
            let face = ElementId::Uuid(agents[3].as_uuid());
            carry(&mut stage, face, "composer".into());
        }
        "handoff-map" => {
            stage.act(|window, cx| window.press("alt-2", cx));
            stage.advance(Duration::from_millis(300));
            let agents = agents_shown(&mut stage);
            carry(
                &mut stage,
                row(agents[3]),
                ElementId::Uuid(agents[2].as_uuid()),
            );
        }
        "thread-title" => stage.act(|window, cx| window.click("thread-title", cx)),
        _ => {}
    }
    stage.advance(Duration::from_millis(400));
    let out = folder.join(format!("thread/{name}.png"));
    std::fs::create_dir_all(out.parent().expect("a folder")).expect("the folder is made");
    stage.save(&out).expect("the picture is written");
    println!("{}", out.display());
}

fn agents_shown(stage: &mut Stage) -> Vec<AgentId> {
    stage.read(|cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            unreachable!()
        };
        cx.fleet().thread_agents(thread).map(|a| a.id).collect()
    })
}

/// Its row in the side panel while the map is shown.
fn row(agent: AgentId) -> ElementId {
    (ElementId::from("tree"), agent.to_string()).into()
}

/// Take hold of something and hold it over something else.
fn carry(stage: &mut Stage, from: ElementId, to: ElementId) {
    let (from, to) = stage.act(|window, _| {
        let middle = |id| window.find(id).bounds().center();
        (middle(from), middle(to))
    });
    stage.act(|window, cx| {
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(down.to_platform_input(), cx)
    });
    for position in [from + point(px(6.), px(6.)), to, to] {
        stage.act(|window, cx| {
            let moved = MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            };
            window.dispatch_event(moved.to_platform_input(), cx)
        });
        stage.advance(Duration::from_millis(50));
    }
}

/// Much of everything, with long names.
fn fill(state: &mut State, thread: ThreadId) {
    let long = "Bartholomew the Exceptionally Thorough";
    let mut agents: Vec<AgentId> = state.thread_agents(thread).map(|a| a.id).collect();
    let first = state.agents[&agents[0]].clone();
    let mut kinds = [
        AgentStatus::Working,
        AgentStatus::Done,
        AgentStatus::Done,
        AgentStatus::Failed,
    ]
    .into_iter()
    .cycle();
    for n in 0..30 {
        let mut agent = first.clone();
        agent.id = AgentId::new();
        agent.persona = Persona::generate(mix(n), []);
        if n % 5 == 0 {
            agent.persona.name = long.into();
        }
        if n > 3 {
            agent.parent = Some(agents[n as usize % 3]);
            agent.origin = AgentOrigin::Native;
        }
        agent.role = "Keeper of the integration tests and their fixtures".into();
        agent.status = kinds.next().expect("endless");
        agent.activity = Some("cargo test --workspace --all-features -- --nocapture".into());
        agent.context = Some(ContextUse {
            used: 20_000 + n * 6_000,
            window: Some(200_000),
        });
        agents.push(agent.id);
        state.agents.insert(agent.id, agent);
    }
    for n in 0..25_usize {
        let task = Task {
            id: TaskId::new(),
            thread,
            title: format!(
                "Move the {n}th part of the session store to the new schema and check it"
            ),
            detail: "Keep reads working all the while.".into(),
            state: [TaskState::Claimed, TaskState::Open, TaskState::Done][n % 3],
            owner: (n % 3 != 1).then(|| agents[n % agents.len()]),
            blocked_by: Vec::new(),
            updated_at: Timestamp::now(),
        };
        state.tasks.insert(task.id, task);
    }
    let it = state.threads.get_mut(&thread).expect("a thread");
    it.title = "Move every session of every customer to the new store without anyone noticing, \
                and then remove the old one with all its tables and its jobs"
        .into();
    for n in 100..112 {
        let url = format!("https://github.com/acme/skylark/pull/{n}");
        it.links.extend(Link::new(&url, None));
    }
}

/// Everything that can go wrong, as the user sees it.
fn fail(state: &mut State, thread: ThreadId) {
    let lead = state.threads[&thread].lead;
    let agent = state.agents.get_mut(&lead).expect("a lead");
    agent.status = AgentStatus::Failed;
    agent.problem = Some("The harness stopped before it was done: exit code 137.".into());
    let bodies = [
        ItemBody::Notice {
            level: NoticeLevel::Info,
            text: "Continued in a new session.".into(),
        },
        tool(
            "cargo test --workspace",
            ToolStatus::Failed,
            "error: no space left on device\n",
        ),
        ItemBody::Notice {
            level: NoticeLevel::Warning,
            text: "The context was compacted. Early details may be forgotten.".into(),
        },
        tool("rm -rf target", ToolStatus::Declined, ""),
        ItemBody::Notice {
            level: NoticeLevel::Error,
            text: "The harness stopped before it was done: exit code 137. Send a message to \
                   go on where it left off."
                .into(),
        },
    ];
    for body in bodies {
        let item = item(ItemId::new(), lead, thread, body);
        state.transcripts.entry(thread).or_default().upsert(item);
    }
}

fn item(id: ItemId, agent: AgentId, thread: ThreadId, body: ItemBody) -> Item {
    Item {
        id,
        agent,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: false,
        body,
    }
}

fn tool(title: &str, status: ToolStatus, output: &str) -> ItemBody {
    ItemBody::Tool(ToolCall {
        call_id: String::new(),
        name: "Bash".into(),
        class: ToolClass::Command,
        title: title.into(),
        input: serde_json::json!({ "command": title }),
        output: output.into(),
        diff: None,
        status,
        exit_code: (status == ToolStatus::Failed).then_some(101),
    })
}

/// Put `count` items of every kind before what is there.
fn lengthen(state: &mut State, thread: ThreadId, count: usize) {
    let agents: Vec<AgentId> = state.thread_agents(thread).map(|a| a.id).collect();
    let answer = "The queue waits for a **free slot** and not for the frame:\n\n\
                  1. `UploadRing::reserve` returns early.\n2. The caller tries again.\n\n\
                  ```rust\nfn reserve(&mut self, bytes: usize) -> Option<Slot> {\n    \
                  self.ring.find(bytes)\n}\n```\n\nThat costs nothing while the ring is empty.";
    let old = (0..count).map(|n| {
        let body = match n % 7 {
            0 => ItemBody::Prompt {
                text: format!("Question {n}: does it stall when the ring is full?"),
                from: None,
                images: Vec::new(),
            },
            1 => ItemBody::Reasoning {
                text: "The ring may be full.".into(),
            },
            2..5 => tool("cargo test -p upload", ToolStatus::Ok, "test result: ok\n"),
            _ => ItemBody::Text {
                text: answer.into(),
            },
        };
        let id = Uuid::from_u128(n as u128 + 1).into(); // before any real one
        item(id, agents[n / 7 % agents.len()], thread, body)
    });
    let transcript = state.transcripts.entry(thread).or_default();
    let new = std::mem::take(&mut transcript.items);
    transcript.items = old.chain(new).collect();
}

fn measure(items: usize) {
    let mut stage = open("busy", WIDE, Appearance::Dark, move |views, thread| {
        lengthen(&mut views[0].state, thread, items);
    });
    let step = Duration::from_millis(50);

    let before = stage.read(|cx| probe::renders("shell", cx));
    for _ in 0..600 {
        stage.run(step);
    }
    let idle = stage.read(|cx| probe::renders("shell", cx)) - before;
    println!("{items} items, nothing happens for 30 s: {idle} frames");

    let each = |stage: &mut Stage, what: &str, act: &mut dyn FnMut(&mut Stage, usize)| {
        let mut times = Vec::new();
        for n in 0..600 {
            let drawn = stage.read(|cx| probe::renders("shell", cx));
            let started = cpu_time();
            act(stage, n);
            let took = cpu_time() - started;
            let drawn = stage.read(|cx| probe::renders("shell", cx)) - drawn;
            if drawn > 0 {
                times.push(took / drawn as u32);
            }
        }
        times.sort();
        let at = |share: f32| times[(share * (times.len() - 1) as f32) as usize];
        println!(
            "{what}: {} samples, median {:.1?}, 95% {:.1?}, worst {:.1?} a frame",
            times.len(),
            at(0.5),
            at(0.95),
            at(1.)
        );
    };
    stage.act(|_, cx| demo::play(cx));
    stage.advance(Duration::from_secs(2));
    each(&mut stage, "ten agents write", &mut |stage, _| {
        stage.run(step)
    });
    let wheel = |stage: &mut Stage, by: f32| {
        stage.act(|window, cx| {
            let delta = ScrollDelta::Pixels(point(px(0.), px(by)));
            window.scroll("transcript", delta, cx);
        });
    };
    each(
        &mut stage,
        "scrolling back while they write",
        &mut |stage, _| {
            wheel(stage, 400.);
            stage.run(step);
        },
    );
    each(
        &mut stage,
        "reading far back while they write",
        &mut |stage, _| stage.run(step),
    );
}

fn cpu_time() -> Duration {
    clock_gettime(ClockId::ThreadCPUTime)
        .try_into()
        .expect("not negative")
}
