//! Makes the demo move: agents write and use tools, machines report their load.

use crate::fleet::{Changes, DaemonId, FleetExt as _, Topic};
use gpui_kit::*;
use hush_core::{
    agent::{AgentStatus, mix},
    event::Event,
    fleet::{AgentLoad, MachineSample, Os},
    ids::*,
    time::Timestamp,
    transcript::*,
};
use hush_net::client::View;
use std::{collections::HashMap, time::Duration};

const STEP: Duration = Duration::from_millis(50);

struct Playing(#[expect(dead_code, reason = "dropping it stops the demo")] Task<()>);
impl Global for Playing {}

/// Start writing, computing and sampling, until the app quits.
pub fn play(cx: &mut App) {
    let task = cx.spawn(async move |cx| {
        let mut scripts: HashMap<AgentId, Script> = HashMap::new();
        let mut step = 0_u64;
        loop {
            step += 1;
            cx.background_executor().timer(STEP).await;
            cx.update(|cx| {
                cx.daemons().update(cx, |daemons, cx| {
                    let ids: Vec<DaemonId> = daemons.list().iter().map(|d| d.id).collect();
                    for id in ids {
                        daemons.play(id, cx, |view| advance(view, step, &mut scripts));
                    }
                })
            });
        }
    });
    cx.set_global(Playing(task));
}

/// Where a working agent is in its endless loop of writing and using a tool.
struct Script {
    seed: u64,
    item: ItemId,
    /// Words still to write, or steps until the tool is done.
    left: u64,
    word: usize,
    writing: bool,
}

fn advance(view: &mut View, step: u64, scripts: &mut HashMap<AgentId, Script>) -> Changes {
    let mut topics = Vec::new();
    let mut apply = |view: &mut View, event: Event| {
        topics.push(Topic::of(&event));
        // Deltas are made from the text they extend, so nothing can be missed.
        let _ = view.state.apply(event);
    };
    let working: Vec<(AgentId, ThreadId)> = view
        .state
        .agents
        .values()
        .filter(|a| a.status == AgentStatus::Working)
        .map(|a| (a.id, a.thread))
        .collect();
    for (agent, thread) in working {
        let seed = mix(agent.as_uuid().as_u128() as u64);
        let script = scripts.entry(agent).or_insert_with(|| {
            let items = view
                .state
                .transcripts
                .get(&thread)
                .map_or(&[][..], |t| &t.items);
            let open = items.iter().rev().find(|i| {
                i.agent == agent && i.streaming && matches!(i.body, ItemBody::Text { .. })
            });
            Script {
                seed,
                item: open.map_or_else(ItemId::new, |i| i.id),
                left: 40 + seed % 60,
                word: seed as usize % PROSE.len(),
                writing: true,
            }
        });
        let existing = view.state.transcripts.get(&thread).and_then(|t| {
            let at = t.items.binary_search_by_key(&script.item, |i| i.id).ok()?;
            Some(&t.items[at])
        });
        let new = |body, streaming| Item {
            id: script.item,
            agent,
            thread,
            turn: None,
            at: Timestamp::now(),
            started_at: None,
            ended_at: None,
            reactions: Vec::new(),
            reply_to: None,
            streaming,
            body,
        };
        if script.left > 0 {
            script.left -= 1;
            if !script.writing {
                continue;
            }
            let word = PROSE[script.word % PROSE.len()];
            script.word += 1;
            let event = match existing.map(|item| &item.body) {
                Some(ItemBody::Text { text }) => Event::ItemDelta {
                    item: script.item,
                    thread,
                    offset: text.len() as u64,
                    text: format!(" {word}"),
                },
                _ => Event::Item {
                    item: new(ItemBody::Text { text: word.into() }, true),
                },
            };
            apply(view, event);
            continue;
        }
        // Finish what is open, and start the other kind.
        if let Some(mut done) = existing.cloned() {
            done.streaming = false;
            if let ItemBody::Tool(call) = &mut done.body {
                call.status = ToolStatus::Ok;
                call.exit_code = Some(0);
                call.output = "ok".into();
                done.ended_at = Some(Timestamp::now());
            }
            apply(view, Event::Item { item: done });
        }
        script.item = ItemId::new();
        script.writing = !script.writing;
        script.seed = mix(script.seed);
        if script.writing {
            script.left = 30 + script.seed % 90;
        } else {
            script.left = 20 + script.seed % 60;
            let (class, title) = TOOLS[script.seed as usize % TOOLS.len()];
            let call = ToolCall {
                call_id: script.item.to_string(),
                name: "Bash".into(),
                class,
                title: title.into(),
                input: serde_json::Value::Null,
                output: String::new(),
                diff: None,
                status: ToolStatus::Running,
                exit_code: None,
            };
            let item = Item {
                id: script.item,
                agent,
                thread,
                turn: None,
                at: Timestamp::now(),
                started_at: None,
                ended_at: None,
                reactions: Vec::new(),
                reply_to: None,
                streaming: true,
                body: ItemBody::Tool(call),
            };
            apply(view, Event::Item { item });
        }
    }

    if step.is_multiple_of(Duration::from_secs(1).div_duration_f32(STEP) as u64) {
        let machines: Vec<MachineId> = view.samples.keys().copied().collect();
        for machine in machines {
            // A second after the last one, also when the clock of a test runs faster.
            let last = view.samples[&machine]
                .back()
                .map(|s| Timestamp(s.at.0 + 1000));
            let Some(sample) = sample(view, machine, last.unwrap_or_else(Timestamp::now)) else {
                continue;
            };
            let history = view.samples.entry(machine).or_default();
            if history.len() >= 120 {
                history.pop_front();
            }
            history.push_back(sample);
            topics.push(Topic::Samples);
        }
    }
    topics.into_iter().collect()
}

/// A plausible reading: claimed cores are busy, others hum, and all of it drifts.
pub(super) fn sample(view: &View, machine: MachineId, at: Timestamp) -> Option<MachineSample> {
    let info = view.state.machines.get(&machine)?.info.as_ref()?;
    // Of a day: an f32 cannot tell the seconds since 1970 apart.
    let seconds = (at.0 % 86_400_000) as f32 / 1000.0;
    let wave = |seed: u64, period: f32| {
        let phase = (mix(seed) % 1000) as f32 / 1000.0;
        let turn = seconds / period + phase;
        (turn * std::f32::consts::TAU).sin() * 0.5 + 0.5
    };
    let leases: Vec<_> = view
        .state
        .leases
        .values()
        .filter(|l| l.machine == machine)
        .collect();
    // Builds come and go, so the whole machine has busier and calmer moments.
    let whole = machine.as_uuid().as_u128() as u64;
    let swell = 0.55 + 0.45 * wave(whole, 37.0).max(wave(whole + 1, 13.0));
    let mut cores: Vec<f32> = info
        .cores
        .iter()
        .map(|core| {
            let seed = machine.as_uuid().as_u128() as u64 ^ u64::from(core.index) << 8;
            if leases.iter().any(|l| l.cores.contains(core.index)) {
                (62.0 + 36.0 * wave(seed, 7.0)) * swell
            } else {
                3.0 + 22.0 * wave(seed, 11.0) * wave(seed + 1, 29.0)
            }
        })
        .collect();
    let gb = (1_u64 << 30) as f32;
    let using = |agent: AgentId, percent: f32, held: usize, own: Vec<(u16, f32)>| AgentLoad {
        agent,
        cpu_percent: percent,
        memory_bytes: (gb * (1.4 + 1.8 * wave(agent.as_uuid().as_u128() as u64, 41.0))) as u64,
        processes: 3 + held as u32,
        cores: if info.os == Os::Linux {
            own
        } else {
            Vec::new()
        },
    };
    let mut agents: Vec<AgentLoad> = leases
        .iter()
        .map(|lease| {
            let own: Vec<(u16, f32)> = lease
                .cores
                .iter()
                .filter_map(|c| Some((c, cores.get(usize::from(c))? * 0.92)))
                .collect();
            let percent = own.iter().map(|(_, load)| load).sum();
            using(lease.agent, percent, lease.cores.len(), own)
        })
        .collect();
    // Two more work without a claim, here and there on what is left.
    let holds = |agent: AgentId| leases.iter().any(|l| l.agent == agent);
    let here = view.state.agents.values().filter(|a| a.machine == machine);
    let others = here.filter(|a| a.status == AgentStatus::Working && !holds(a.id));
    for (nth, agent) in others.take(2).enumerate() {
        let open = info.cores.iter().enumerate().rev();
        let open = open.filter(|(_, c)| !leases.iter().any(|l| l.cores.contains(c.index)));
        let own: Vec<(u16, f32)> = open
            .skip(nth)
            .step_by(3)
            .take(3)
            .map(|(at, core)| {
                let seed = u64::from(core.index) + nth as u64;
                let more = 18.0 + 40.0 * wave(seed, 9.0);
                cores[at] = (cores[at] + more).min(100.0);
                (core.index, more)
            })
            .collect();
        let percent = own.iter().map(|(_, load)| load).sum();
        agents.push(using(agent.id, percent, 0, own));
    }
    let busy = cores.iter().sum::<f32>();
    let claimed: u64 = agents.iter().map(|a| a.memory_bytes).sum();
    Some(MachineSample {
        machine,
        at,
        cpu_percent: busy / cores.len().max(1) as f32,
        load1: busy / 100.0,
        memory_used: info.memory_bytes / 4 + claimed + (gb * wave(3, 53.0)) as u64,
        memory_total: info.memory_bytes,
        agents,
        cores,
    })
}

const TOOLS: [(ToolClass, &str); 5] = [
    (ToolClass::Command, "cargo test -p render"),
    (ToolClass::Read, "crates/render/src/texture/pool.rs"),
    (ToolClass::Search, "fn upload"),
    (ToolClass::Edit, "crates/render/src/level.rs"),
    (ToolClass::Command, "cargo clippy --workspace"),
];

/// Joined with spaces, so Markdown spans several of them.
const PROSE: [&str; 64] = [
    "The",
    "test",
    "now",
    "waits",
    "for",
    "the",
    "fence",
    "before",
    "it",
    "reads",
    "back.",
    "That",
    "was",
    "the",
    "whole",
    "problem:",
    "`map_async`",
    "returned",
    "early",
    "and",
    "the",
    "buffer",
    "was",
    "**still",
    "in",
    "use**.",
    "\n\n",
    "Next",
    "I",
    "compare",
    "both",
    "images",
    "pixel",
    "by",
    "pixel.",
    "A",
    "difference",
    "below",
    "2%",
    "is",
    "noise",
    "from",
    "the",
    "driver,",
    "so",
    "the",
    "threshold",
    "stays",
    "at",
    "`0.02`.",
    "\n\n- ",
    "the",
    "small",
    "mips",
    "come",
    "first\n-",
    "large",
    "ones",
    "follow",
    "over",
    "eight",
    "frames\n\n",
    "Then",
    "I run it again.",
];
