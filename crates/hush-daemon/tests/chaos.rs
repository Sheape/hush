//! Agents and a user doing random things at random moments, in every mode. Whatever
//! happens, threads must come to rest and nothing may be lost or left behind.

mod support;

use hush_core::{
    agent::*, fleet::CoreRequest, harness::Capabilities, orchestration::*, request::*,
    transcript::*,
};
use hush_harness::{Event, TurnOutcome};
use hush_protocol::AgentTool;
use hush_protocol::Request;
use proptest::prelude::*;
use std::time::Duration;
use support::*;

/// A small repeatable source of choices.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }
}

fn claim(count: u16) -> AgentTool {
    AgentTool::ClaimCores {
        machine: None,
        count: Some(count),
        cores: None,
        prefer: None,
        reason: None,
    }
}

/// A turn that does a few arbitrary things, some of them not allowed.
async fn misbehave(turn: Turn, seed: u64) -> TurnOutcome {
    let mut dice = Dice(seed ^ turn.number.wrapping_mul(7919));
    for step in 0..dice.roll(5) {
        match dice.roll(14) {
            0 => turn.say("some words to stream {name}").await,
            // Slow enough to be cut off in the middle.
            1 if dice.roll(2) == 0 => {
                let pause = Duration::from_millis(dice.roll(4));
                turn.say_slowly("some words to stream {name}", pause).await;
            }
            1 => {
                let name = format!("call {step}");
                turn.call(None, &name, ToolStatus::Running).await;
                tokio::time::sleep(Duration::from_millis(dice.roll(10))).await;
                turn.call(None, &name, ToolStatus::Ok).await;
            }
            2 | 3 if dice.roll(2) == 0 => drop(turn.tool(Turn::spawn("a job")).await),
            4 => {
                let timeout_secs = Some(dice.roll(2) as u32);
                drop(
                    turn.tool(AgentTool::WaitAgents {
                        agents: vec![],
                        timeout_secs,
                    })
                    .await,
                );
            }
            // Rare enough that a conversation dies out.
            5 if dice.roll(3) == 0 => {
                let list = turn.tool(AgentTool::ListAgents).await.unwrap_or_default();
                let names: Vec<_> = list.lines().filter_map(|l| l.split(',').next()).collect();
                if names.is_empty() {
                    continue; // Its mode does not offer the list.
                }
                let agent = names[dice.roll(names.len() as u64) as usize].to_string();
                drop(
                    turn.tool(AgentTool::MessageAgent {
                        agent,
                        text: "psst".into(),
                    })
                    .await,
                );
            }
            6 => {
                let body = RequestBody::Approval {
                    title: "may I".into(),
                    detail: None,
                    always: Some("This, in this session.".into()),
                };
                turn.ask(body).await;
            }
            7 => {
                let accept = dice.roll(3) == 0;
                drop(
                    turn.tool(AgentTool::Verdict {
                        accept,
                        notes: "hm".into(),
                    })
                    .await,
                );
            }
            8 => {
                let title = format!("task {step}");
                let add = AgentTool::AddTask {
                    title,
                    detail: None,
                    blocked_by: vec![],
                };
                drop(turn.tool(add).await);
            }
            9 => {
                let sub = |status| Event::Subagent {
                    key: turn.key("sub"),
                    parent: None,
                    name: None,
                    task: None,
                    model: None,
                    status,
                };
                turn.emit(sub(AgentStatus::Working)).await;
                turn.emit(sub(AgentStatus::Done)).await;
            }
            10 => turn.spend(100).await,
            11 => drop(turn.tool(claim(dice.roll(9) as u16)).await),
            12 => drop(turn.tool(AgentTool::ReleaseCores).await),
            _ => tokio::time::sleep(Duration::from_millis(dice.roll(4))).await,
        }
    }
    let failed = |message: &str| TurnOutcome::Failed {
        message: message.into(),
    };
    match dice.roll(20) {
        0 => failed("oops"),
        1 => failed(CRASH),
        2 => failed(VANISH),
        3 => TurnOutcome::LimitReached {
            message: "come back later".into(),
        },
        _ => TurnOutcome::Completed,
    }
}

fn modes() -> impl Strategy<Value = Orchestration> {
    let limits =
        (1..4u16, 1..8u16, 1..3u8).prop_map(|(max_running, max_total, max_depth)| SpawnLimits {
            max_running,
            max_total,
            max_depth,
        });
    let stage = |i: usize| Stage {
        name: format!("stage {i}"),
        instructions: "do".into(),
        agent: claude(),
    };
    prop_oneof![
        Just(Orchestration::Solo { agent: claude() }),
        limits.clone().prop_map(orchestrator),
        (2..5usize, limits).prop_map(|(n, limits)| Orchestration::Team {
            members: (0..n)
                .map(|i| Member {
                    role: format!("m{i}"),
                    brief: "x".into(),
                    agent: codex()
                })
                .collect(),
            limits,
        }),
        (1..5usize).prop_map(move |n| Orchestration::Pipeline {
            stages: (0..n).map(stage).collect()
        }),
        (1..4u8).prop_map(|max_rounds| Orchestration::ReviewLoop {
            author: claude(),
            reviewer: codex(),
            max_rounds,
        }),
    ]
}

#[derive(Debug, Clone)]
enum Nudge {
    Say(u64),
    Stop(u64),
    StopAll,
    Give(u64),
    Rest(u64),
}

fn nudges() -> impl Strategy<Value = Vec<Nudge>> {
    let nudge = prop_oneof![
        3 => any::<u64>().prop_map(Nudge::Say),
        2 => any::<u64>().prop_map(Nudge::Stop),
        1 => Just(Nudge::StopAll),
        2 => any::<u64>().prop_map(Nudge::Give),
        4 => (0..15u64).prop_map(Nudge::Rest),
    ];
    prop::collection::vec(nudge, 0..12)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 60,
        // Shrinking a hang would wait out the timeout each time.
        max_shrink_iters: 0,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn everything_comes_to_rest(
        mode in modes(),
        seed in any::<u64>(),
        steer in any::<bool>(),
        nudges in nudges(),
    ) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(play(mode, seed, steer, nudges));
    }
}

async fn play(mode: Orchestration, seed: u64, steer: bool, nudges: Vec<Nudge>) {
    let dir = std::sync::Arc::new(tempfile::tempdir().unwrap());
    let abilities = Capabilities { steer, ..full() };
    let world = World::with(dir, abilities, script(move |turn| misbehave(turn, seed))).await;
    let thread = world.thread(mode.clone(), "the request").await;

    // Answers whatever is asked, some of it too late.
    let (inbox, seen) = (world.inbox.clone(), world.seen.clone());
    let user = tokio::spawn(async move {
        loop {
            let open: Vec<_> = seen
                .lock()
                .unwrap()
                .state
                .requests
                .keys()
                .copied()
                .collect();
            for request in open {
                let (reply, _) = tokio::sync::oneshot::channel();
                let answer = Answer::Allow { always: false };
                let request = Request::Answer { request, answer };
                let caller = hush_daemon::hub::Caller::User;
                let _ = inbox.send(hush_daemon::hub::Msg::Call {
                    conn: CONN,
                    caller,
                    request,
                    reply,
                });
            }
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
    });

    let mut said = vec![];
    for (i, nudge) in nudges.into_iter().enumerate() {
        let agents: Vec<_> = world
            .state()
            .agents
            .values()
            .filter(|a| a.origin != AgentOrigin::Native)
            .map(|a| a.id)
            .collect();
        let pick = |n: u64| agents[n as usize % agents.len()];
        match nudge {
            Nudge::Say(n) => {
                let text = format!("user message {i};");
                world.send(pick(n), &text).await;
                said.push(text);
            }
            Nudge::Stop(n) => drop(world.call(Request::Interrupt { agent: pick(n) }).await),
            Nudge::StopAll => drop(world.call(Request::StopThread { thread }).await),
            Nudge::Give(n) => {
                let request = CoreRequest::Count {
                    count: (n >> 32) as u16 % 4,
                    prefer: None,
                };
                let (agent, reason) = (pick(n), None);
                let give = Request::ClaimCores {
                    agent,
                    machine: here(),
                    request,
                    reason,
                };
                drop(world.call(give).await);
            }
            Nudge::Rest(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        }
    }

    world
        .at_rest(|s| {
            s.agents.values().all(|a| {
                a.queued.is_empty()
                    || a.status == AgentStatus::Stopped && a.queued.iter().all(|m| m.from.is_some())
            })
        })
        .await;
    user.abort();

    let state = world.state();
    assert!(state.requests.is_empty(), "requests were left open");
    assert!(
        state.leases.values().all(|l| l.by_user),
        "an agent kept cores after its turn"
    );
    let items = world.transcript(thread).await;
    assert!(
        items.iter().all(|i| !i.streaming),
        "an item never finished streaming"
    );
    let running =
        |i: &Item| matches!(&i.body, ItemBody::Tool(c) if c.status == ToolStatus::Running);
    assert!(!items.iter().any(running), "a tool call never ended");
    let alone = said.is_empty();
    for text in said {
        let times = items
            .iter()
            .filter(|i| matches!(&i.body, ItemBody::Prompt { text: t, from: None, .. } if t.contains(&text)))
            .count();
        assert_eq!(times, 1, "{text} was delivered {times} times");
    }
    if let Orchestration::Orchestrator { limits, .. } | Orchestration::Team { limits, .. } = mode {
        let delegated = state
            .agents
            .values()
            .filter(|a| a.origin == AgentOrigin::Delegated);
        assert!(delegated.count() <= limits.max_total as usize);
        // The user may start more.
        let most = world
            .seen
            .lock()
            .unwrap()
            .most_running
            .get(&thread)
            .copied();
        assert!(
            !alone || most.unwrap_or(0) <= limits.max_running as usize,
            "{most:?} ran at once"
        );
    }
    world.stop().await;
}
