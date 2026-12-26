//! The matrix and the review, for any plan.

use hush_app::config::{
    matrix::{Cell, Installed, Matrix, Row, SUBJECTS},
    review::{Review, Share},
    share::{Known, Shares, Why},
};
use hush_app::fleet::DaemonId;
use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_protocol::sync::*;
use proptest::{collection::vec, prelude::*, sample::Index};
use std::collections::{BTreeMap, HashSet};

type Thing = (Option<HarnessKind>, Subject, &'static str);

fn thing() -> impl Strategy<Value = Thing> {
    let harness = proptest::sample::select(HarnessKind::ALL.to_vec());
    let subject = proptest::sample::select(SUBJECTS.to_vec());
    let name = proptest::sample::select(vec!["docs", "issues", "notes", "just"]);
    (harness, any::<bool>(), subject, name).prop_map(|(kind, own, subject, name)| match subject {
        Subject::Harness => (Some(kind), subject, kind.label()),
        Subject::Tool => (None, subject, name),
        Subject::Instructions => (Some(kind), subject, "Instructions"),
        Subject::McpServer => (Some(kind), subject, name),
        Subject::Skill => (own.then_some(kind), subject, name),
    })
}

fn conflict() -> impl Strategy<Value = Option<Conflict>> {
    let kinds = vec![Conflict::Edited, Conflict::Removed, Conflict::Existing];
    proptest::option::of(proptest::sample::select(kinds))
}

/// The machines of one plan among several daemons, with the last left out.
fn split(plan: &Plan) -> (Vec<Share>, Vec<MachinePlan>) {
    let mut shares: Vec<Share> = (0..2)
        .map(|at| Share {
            daemon: DaemonId::nth(at),
            plan: Plan {
                id: format!("{} of {at}", plan.id),
                machines: vec![],
            },
        })
        .collect();
    let mut left_out = Vec::new();
    for (at, part) in plan.machines.iter().enumerate() {
        match &part.error {
            Some(_) => left_out.push(part.clone()),
            None => shares[at % 2].plan.machines.push(part.clone()),
        }
    }
    (shares, left_out)
}

/// As a daemon makes it: each thing is either to be changed or settled, and a machine
/// that could not be examined has neither.
fn plan(id: &'static str) -> impl Strategy<Value = Plan> {
    let item = (thing(), conflict(), 0u8..2, any::<bool>());
    let part = (vec(item, 0..12), proptest::bool::weighted(0.15));
    vec(part, 0..6).prop_map(move |parts| {
        let machines = parts.into_iter().enumerate();
        let machines = machines.map(|(at, (mut items, fails))| {
            let mut seen = HashSet::new();
            items.retain(|(thing, ..)| !fails && seen.insert(*thing));
            let mut part = MachinePlan {
                machine: MachineId::from(uuid::Uuid::from_u128(at as u128)),
                changes: vec![],
                error: fails.then(|| "Out of reach".into()),
                notes: vec![],
                settled: vec![],
            };
            for ((harness, subject, name), conflict, version, differs) in items {
                if differs {
                    part.changes.push(Change {
                        id: format!("{subject:?}/{harness:?}/{name}"),
                        harness,
                        subject,
                        action: Action::Change,
                        name: name.into(),
                        target: "a file".into(),
                        diff: Some(format!("+ {version}\n")),
                        drifted: false,
                        conflict,
                        note: None,
                    });
                } else {
                    part.settled.push(Settled {
                        harness,
                        subject,
                        name: name.into(),
                    });
                }
            }
            part
        });
        Plan {
            id: id.into(),
            machines: machines.collect(),
        }
    })
}

fn installed() -> impl Strategy<Value = Installed> {
    let kinds = proptest::sample::subsequence(HarnessKind::ALL.to_vec(), 0..=7);
    vec(kinds, 6).prop_map(|machines| {
        let version = |kind| (kind, "1.0".to_string());
        machines
            .into_iter()
            .enumerate()
            .map(|(at, kinds)| {
                let id = MachineId::from(uuid::Uuid::from_u128(at as u128));
                (id, kinds.into_iter().map(version).collect())
            })
            .collect()
    })
}

fn is_about(row: &Row, harness: Option<HarnessKind>, subject: Subject, name: &str) -> bool {
    let same = match subject {
        Subject::Harness => row.harness == harness,
        _ => row.name == name,
    };
    row.subject == subject && same
}

proptest! {
    #[test]
    fn the_matrix_says_what_the_plan_says(plan in plan("a"), installed in installed()) {
        let matrix = Matrix::new(plan.machines.iter(), &installed);
        let machines: Vec<_> = plan.machines.iter().map(|part| part.machine).collect();
        prop_assert_eq!(&matrix.machines, &machines, "every machine once, in the plan's order");

        let mut names = HashSet::new();
        for row in &matrix.rows {
            prop_assert_eq!(row.cells.len(), machines.len());
            prop_assert!(names.insert((row.subject, row.name.clone())), "two rows for {}", row.name);
        }
        let order = |row: &Row| SUBJECTS.iter().position(|s| *s == row.subject);
        prop_assert!(matrix.rows.is_sorted_by_key(order));

        for (column, part) in plan.machines.iter().enumerate() {
            // Every change is in exactly one cell: the one of its row and machine.
            let mut shown = vec![0; part.changes.len()];
            for row in &matrix.rows {
                let settled = part
                    .settled
                    .iter()
                    .any(|s| is_about(row, s.harness, s.subject, &s.name));
                match &row.cells[column] {
                    Cell::Differs(changes) => {
                        prop_assert!(!changes.is_empty());
                        for at in changes {
                            let change = &part.changes[*at];
                            shown[*at] += 1;
                            prop_assert!(is_about(row, change.harness, change.subject, &change.name));
                        }
                    }
                    Cell::Agrees => prop_assert!(settled),
                    Cell::Absent => prop_assert!(!settled && part.error.is_none()),
                    Cell::Unknown => prop_assert!(part.error.is_some()),
                }
            }
            prop_assert!(shown.iter().all(|times| *times == 1), "{shown:?}");
            // And nothing the plan or the daemon knows of is missing.
            for s in &part.settled {
                prop_assert!(matrix.rows.iter().any(|r| is_about(r, s.harness, s.subject, &s.name)));
            }
            for kind in installed[&part.machine].keys() {
                prop_assert!(matrix.rows.iter().any(|r| r.harness == Some(*kind)));
            }
        }
    }

    /// The user ticks boxes while newer plans arrive. What is sent is the plan on
    /// screen, and of its conflicts exactly those that were ticked as they are now.
    #[test]
    fn only_what_was_seen_and_picked_is_accepted(
        first in plan("a"),
        steps in vec(prop_oneof![
            4 => (any::<Index>(), any::<Index>(), any::<bool>())
                .prop_map(|(machine, change, on)| Err((machine, change, on))),
            1 => plan("b").prop_map(Ok),
        ], 0..24),
    ) {
        let mut review = {
            let (shares, left_out) = split(&first);
            Review::new(shares, left_out)
        };
        let mut now = first;
        let mut wanted: BTreeMap<(MachineId, ChangeId), Change> = BTreeMap::new();
        for step in steps {
            match step {
                Ok(newer) => {
                    let (shares, left_out) = split(&newer);
                    review.renew(shares, left_out);
                    now = newer;
                    wanted.retain(|(machine, _), seen| {
                        let mut parts = now.machines.iter().filter(|p| p.machine == *machine);
                        parts.any(|p| p.changes.contains(seen))
                    });
                }
                Err((machine, change, on)) => {
                    if now.machines.is_empty() {
                        continue;
                    }
                    let part = machine.get(&now.machines);
                    if part.changes.is_empty() {
                        continue;
                    }
                    let change = change.get(&part.changes);
                    review.pick(part.machine, &change.id, on);
                    let key = (part.machine, change.id.clone());
                    if on && change.conflict.is_some() {
                        wanted.insert(key, change.clone());
                    } else if !on {
                        wanted.remove(&key);
                    }
                }
            }
        }
        let accepted = review.accept();
        // Every daemon with something to do gets its own plan and its own picks, no other
        // hears anything.
        let is_done = |machine: MachineId, change: &Change| {
            change.conflict.is_none() || wanted.contains_key(&(machine, change.id.clone()))
        };
        let mut orders = accepted.orders().iter();
        for share in split(&now).0 {
            let changes = share.plan.machines.iter().flat_map(|part| {
                let machine = part.machine;
                part.changes.iter().filter(move |c| is_done(machine, c))
            });
            let changes = changes.count();
            if changes == 0 {
                continue;
            }
            let order = orders.next().expect("an order");
            prop_assert_eq!(order.daemon, share.daemon);
            prop_assert_eq!(&order.plan, &share.plan.id);
            prop_assert_eq!(order.changes, changes);
            let sent = order.picked.iter().map(|pick| (pick.machine, pick.change.clone()));
            let its = |(machine, _): &&(MachineId, ChangeId)| {
                share.plan.machines.iter().any(|part| part.machine == *machine)
            };
            let picked = wanted.keys().filter(its).cloned().collect::<Vec<_>>();
            prop_assert_eq!(sent.collect::<Vec<_>>(), picked);
        }
        prop_assert!(orders.next().is_none());

        // What the user is told matches what the daemon will do with that.
        let mut left_out = 0;
        for part in &now.machines {
            let (done, kept): (Vec<_>, Vec<_>) = part.changes.iter().partition(|c| {
                c.conflict.is_none() || wanted.contains_key(&(part.machine, c.id.clone()))
            });
            left_out += kept.len();
            let told = accepted.counts.iter().find(|(machine, _)| *machine == part.machine);
            prop_assert_eq!(told.map_or(0, |(_, count)| *count), done.len());
        }
        prop_assert_eq!(accepted.kept, left_out);
    }

    /// However many daemons know a machine, one of them is asked for it, or the user is
    /// told why none is.
    #[test]
    fn every_machine_is_asked_for_once(
        daemons in vec((any::<bool>(), proptest::option::of(0u8..6), vec((0u8..6, any::<bool>()), 0..6)), 0..5),
    ) {
        let id = |at: u8| MachineId::from(uuid::Uuid::from_u128(at.into()));
        let daemons: Vec<Known> = daemons
            .into_iter()
            .enumerate()
            .map(|(at, (online, own, others))| Known {
                daemon: DaemonId::nth(at as u32),
                online,
                own: own.map(id),
                others: others.into_iter().map(|(at, linked)| (id(at), linked)).collect(),
            })
            .collect();
        let shares = Shares::new(&daemons);
        let asked = shares.asked.iter().flat_map(|(daemon, machines)| {
            machines.iter().map(move |machine| (*machine, Some(*daemon)))
        });
        let named = asked.chain(shares.left_out.iter().map(|(machine, _)| (*machine, None)));
        let named: Vec<_> = named.collect();
        let once: BTreeMap<_, _> = named.iter().copied().collect();
        prop_assert_eq!(once.len(), named.len(), "a machine twice");
        let known: HashSet<_> = daemons
            .iter()
            .flat_map(|d| d.own.into_iter().chain(d.others.iter().map(|(machine, _)| *machine)))
            .collect();
        prop_assert_eq!(&once.keys().copied().collect::<HashSet<_>>(), &known);
        // An empty list would mean all machines.
        prop_assert!(shares.asked.iter().all(|(_, machines)| !machines.is_empty()));

        for (machine, daemon) in once {
            let mut own = daemons.iter().filter(|d| d.own == Some(machine)).peekable();
            let has_own = own.peek().is_some();
            let own_online = own.any(|d| d.online);
            match daemon {
                Some(asked) => {
                    let asked = daemons.iter().find(|d| d.daemon == asked).unwrap();
                    prop_assert!(asked.online);
                    prop_assert_eq!(has_own, asked.own == Some(machine), "its own daemon wins");
                }
                None => {
                    prop_assert!(!own_online);
                    let (_, why) = shares.left_out.iter().find(|(m, _)| *m == machine).unwrap();
                    if let Why::Offline(daemon) = why {
                        prop_assert!(daemons.iter().any(|d| d.daemon == *daemon && !d.online));
                    }
                }
            }
        }
    }
}

#[test]
fn refreshing_a_pick_tracks_the_machine_and_the_exact_diff() {
    let (first, second) = (MachineId::new(), MachineId::new());
    let id = "mcp/codex/web".to_owned();
    let part = |machine| MachinePlan {
        machine,
        changes: vec![Change {
            id: id.clone(),
            harness: Some(HarnessKind::Codex),
            subject: Subject::McpServer,
            action: Action::Change,
            name: "web".into(),
            target: "~/.codex/config.toml".into(),
            diff: Some("- command = mine\n+ command = shared\n".into()),
            drifted: false,
            conflict: Some(Conflict::Existing),
            note: None,
        }],
        error: None,
        notes: vec![],
        settled: vec![],
    };
    let mut share = Share {
        daemon: DaemonId::LOCAL,
        plan: Plan {
            id: "old".into(),
            machines: vec![part(first), part(second)],
        },
    };
    let mut review = Review::new(vec![share.clone()], vec![]);
    review.pick(first, &id, true);
    let old = review.accept();
    share.plan.id = "new".into();
    share.plan.machines.reverse();
    review.renew(vec![share.clone()], vec![]);
    assert_eq!(review.selection(0).unwrap().counts(), (0, 1));
    assert_eq!(review.selection(1).unwrap().counts(), (1, 0));
    let accepted = review.accept();
    assert_ne!(accepted, old);
    assert_eq!(accepted.counts, [(first, 1)]);
    assert_eq!(accepted.kept, 1);
    let order = &accepted.orders()[0];
    assert_eq!(order.plan, "new");
    let run = crate::daemon::begun(&share.plan, &order.picked);
    assert!(matches!(run.steps[0].state, StepState::Skipped { .. }));
    assert_eq!(run.steps[1].state, StepState::Waiting);

    share.plan.id = "edited".into();
    share.plan.machines[1].changes[0].diff = Some("+ command = different\n".into());
    review.renew(vec![share], vec![]);
    let accepted = review.accept();
    assert_eq!((accepted.total(), accepted.kept), (0, 2));
    assert!(accepted.orders().is_empty());
}
