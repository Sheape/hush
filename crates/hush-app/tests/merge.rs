//! Whatever several daemons know, the merged reads show each thing exactly once.

use hush_app::{
    demo,
    fleet::{Fleet, Of},
};
use hush_core::{
    agent::Agent, fleet::*, harness::HarnessKind, limits::*, project::Thread, state::State,
    time::Timestamp,
};
use hush_net::client::View;
use proptest::{collection::vec, prelude::*};
use std::{collections::BTreeSet, sync::LazyLock};
use uuid::Uuid;

/// Few enough ids that daemons often share some.
const IDS: u8 = 6;

#[derive(Debug, Clone)]
struct Daemon {
    online: bool,
    threads: Vec<u8>,
    /// Id, whether the daemon runs on it, cores.
    machines: Vec<(u8, bool, u8)>,
    leases: Vec<u8>,
    limits: Vec<Reading>,
}

#[derive(Debug, Clone)]
struct Reading {
    codex: bool,
    account: Option<u8>,
    machine: u8,
    at: i64,
    worked: bool,
}

fn daemon() -> impl Strategy<Value = Daemon> {
    let reading = (
        any::<bool>(),
        proptest::option::of(0..3_u8),
        0..IDS,
        0..9_i64,
        any::<bool>(),
    )
        .prop_map(|(codex, account, machine, at, worked)| Reading {
            codex,
            account,
            machine,
            at,
            worked,
        });
    (
        any::<bool>(),
        vec(0..IDS, 0..5),
        vec((0..IDS, any::<bool>(), 1..9_u8), 0..5),
        vec(0..IDS, 0..4),
        vec(reading, 0..5),
    )
        .prop_map(|(online, threads, machines, leases, limits)| Daemon {
            online,
            threads,
            machines,
            leases,
            limits,
        })
}

fn id<T: From<Uuid>>(n: u8) -> T {
    Uuid::from_u128(u128::from(n) + 1).into()
}

/// Complete entities to copy.
static EXAMPLE: LazyLock<State> = LazyLock::new(|| demo::views().remove(0).state);

fn view(daemon: &Daemon) -> View {
    let mut state = State::default();
    let thread = EXAMPLE.threads.values().next().expect("a thread");
    let agent = EXAMPLE.agents.values().next().expect("an agent");
    let machine = EXAMPLE.machines.values().next().expect("a machine");
    let lease = EXAMPLE.leases.values().next().expect("a lease");
    for n in &daemon.threads {
        let (thread_id, lead) = (id(*n), id(*n));
        let thread = Thread {
            id: thread_id,
            lead,
            ..thread.clone()
        };
        let agent = Agent {
            id: lead,
            thread: thread_id,
            ..agent.clone()
        };
        state.threads.insert(thread_id, thread);
        state.agents.insert(lead, agent);
    }
    for (n, local, cores) in &daemon.machines {
        let mut machine = Machine {
            id: id(*n),
            name: format!("machine {}", n % 2), // names are not unique
            link: if *local {
                MachineLink::Local
            } else {
                MachineLink::Daemon {
                    address: "elsewhere".into(),
                }
            },
            ..machine.clone()
        };
        let info = machine.info.as_mut().expect("a known machine");
        info.cores.truncate((*cores).into());
        state.machines.insert(machine.id, machine);
    }
    for n in &daemon.leases {
        let lease = CoreLease {
            id: id(*n),
            ..lease.clone()
        };
        state.leases.insert(lease.id, lease);
    }
    for reading in &daemon.limits {
        state.limits.push(AccountLimits {
            harness: if reading.codex {
                HarnessKind::Codex
            } else {
                HarnessKind::ClaudeCode
            },
            machine: id(reading.machine),
            account: reading.account.map(|a| a.to_string()),
            plan: None,
            windows: reading
                .worked
                .then(|| LimitWindow {
                    label: "Weekly".into(),
                    used_percent: 10.,
                    resets_at: None,
                    length_secs: None,
                })
                .into_iter()
                .collect(),
            credits: Vec::new(),
            fetched_at: Timestamp(reading.at),
            error: None,
        });
    }
    View {
        state,
        ..View::default()
    }
}

/// Each of `known` once, and from a connected daemon if one has it.
fn exactly_once<'a, T: 'a, I: Ord + Copy + std::fmt::Debug>(
    shown: impl IntoIterator<Item = Of<'a, T>>,
    id: impl Fn(&T) -> I,
    known: impl Iterator<Item = (I, bool)> + Clone,
) -> Result<(), TestCaseError> {
    let mut seen = BTreeSet::new();
    for of in shown {
        let id = id(&of);
        prop_assert!(seen.insert(id), "{id:?} is shown twice");
        let reachable = known.clone().any(|(other, online)| other == id && online);
        prop_assert_eq!(of.online, reachable, "{:?}", id);
    }
    let all: BTreeSet<I> = known.map(|(id, _)| id).collect();
    prop_assert_eq!(seen, all);
    Ok(())
}

proptest! {
    #[test]
    fn merging_neither_loses_nor_repeats(daemons in vec(daemon(), 0..5)) {
        let views: Vec<View> = daemons.iter().map(view).collect();
        let parts = || daemons.iter().zip(&views);
        let fleet = Fleet::of(
            parts().enumerate().map(|(i, (d, view))| (i as u32, d.online, view)),
        );

        let known = parts().flat_map(|(d, v)| v.state.threads.keys().map(|id| (*id, d.online)));
        exactly_once(fleet.threads(), |t| t.id, known.clone())?;
        for (id, _) in known.clone() {
            // Lists and lookups agree on whose thread it is.
            let listed = fleet.threads().find(|t| t.id == id).map(|t| t.daemon);
            prop_assert_eq!(fleet.thread(id).map(|t| t.daemon), listed);
            prop_assert_eq!(fleet.thread_agents(id).count(), 1);
        }
        let known = parts().flat_map(|(d, v)| v.state.agents.keys().map(|id| (*id, d.online)));
        exactly_once(fleet.agents(), |a| a.id, known)?;

        let known = parts().flat_map(|(d, v)| v.state.machines.keys().map(|id| (*id, d.online)));
        exactly_once(fleet.machines(), |m| m.id, known)?;
        for machine in fleet.machines() {
            let own = parts().any(|(d, v)| {
                d.online == machine.online
                    && v.state.machines.get(&machine.id).is_some_and(|m| m.link == MachineLink::Local)
            });
            prop_assert_eq!(machine.link == MachineLink::Local, own, "its own daemon knows best");
            prop_assert_eq!(fleet.machine(machine.id).map(|m| m.it), Some(machine.it));
        }
        let machines = fleet.machines();
        let up = machines.iter().filter(|m| m.online && m.status == MachineStatus::Online);
        let cores: usize = up.map(|m| m.info.as_ref().unwrap().cores.len()).sum();
        prop_assert_eq!(fleet.capacity().cores, cores);

        // Readings of a named account belong together, others only on one machine.
        let account = |l: &AccountLimits| {
            (l.harness, l.account.clone(), l.account.is_none().then_some(l.machine))
        };
        let worth = |l: &AccountLimits| (!l.windows.is_empty(), l.fetched_at);
        let mut seen = BTreeSet::new();
        for limits in fleet.limits() {
            prop_assert!(seen.insert(account(&limits)), "an account is shown twice");
            let best = views.iter().flat_map(|v| &v.state.limits)
                .filter(|l| account(l) == account(&limits)).map(worth).max();
            prop_assert_eq!(Some(worth(&limits)), best);
        }
        let all = views.iter().flat_map(|v| &v.state.limits).map(account).collect::<BTreeSet<_>>();
        prop_assert_eq!(seen, all);

        // Grouping drops no reading and puts none with another account.
        let groups = fleet.all_limits();
        prop_assert!(groups.iter().all(|g| g.iter().all(|l| account(l) == account(&g[0]))));
        prop_assert!(groups.iter().all(|g| g.is_sorted_by(|a, b| worth(a) >= worth(b))));
        let known: usize = views.iter().map(|v| v.state.limits.len()).sum();
        prop_assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), known);
    }
}
