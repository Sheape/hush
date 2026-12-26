//! The core grid's layout and what a gesture on it selects, for any machine at any width,
//! and the sums at the top of the page, for any fleet.

use hush_app::{
    fleet::Fleet,
    fleet_view::{
        grid::{
            layout::{Layout, Step, layout},
            load::{Whose, split, total},
        },
        totals::Totals,
    },
};
use hush_core::{
    fleet::*,
    ids::{AgentId, LeaseId, MachineId},
    time::Timestamp,
};
use hush_net::client::View;
use proptest::prelude::*;
use std::collections::BTreeSet;

fn class() -> impl Strategy<Value = CoreClass> {
    prop_oneof![
        Just(CoreClass::Performance),
        Just(CoreClass::Efficiency),
        Just(CoreClass::LowPower),
        Just(CoreClass::Uniform),
    ]
}

/// Physical cores of any class with one to eight threads, numbered in any order, as on
/// machines where siblings are not neighbours.
fn machine() -> impl Strategy<Value = Vec<Core>> {
    let physical = (
        class(),
        prop_oneof![4 => Just(1_usize), 4 => Just(2), 1 => 3..=8_usize],
    );
    prop::collection::vec(physical, 1..100).prop_flat_map(|cores| {
        let threads: usize = cores.iter().map(|(_, threads)| threads).sum();
        let numbers = Just((0..threads as u16).collect::<Vec<_>>()).prop_shuffle();
        numbers.prop_map(move |numbers| {
            let mut left = &numbers[..];
            let mut out = Vec::new();
            for (class, threads) in &cores {
                let (own, rest) = left.split_at(*threads);
                left = rest;
                let physical = *own.iter().min().unwrap();
                out.extend(own.iter().map(|index| Core {
                    index: *index,
                    physical,
                    class: *class,
                }));
            }
            out.sort_by_key(|core| core.index);
            out
        })
    })
}

fn info(cores: Vec<Core>, mac: bool) -> MachineInfo {
    MachineInfo {
        hostname: "h".into(),
        os: if mac { Os::MacOs } else { Os::Linux },
        arch: "a".into(),
        cpu_model: "c".into(),
        cores,
        memory_bytes: 1000,
    }
}

fn reading(machine: MachineId, cores: &[f32]) -> MachineSample {
    MachineSample {
        machine,
        at: Timestamp(0),
        cores: cores.to_vec(),
        cpu_percent: cores.iter().sum::<f32>() / cores.len().max(1) as f32,
        load1: 0.,
        memory_used: 700,
        memory_total: 1000,
        agents: Vec::new(),
    }
}

type AnyMachine = (
    Option<Vec<Core>>,
    MachineStatus,
    Vec<BTreeSet<u16>>,
    Option<Vec<f32>>,
);

/// Its cores, claims that may overlap or name cores it lacks, and a reading that may be
/// of another size.
fn any_machine() -> impl Strategy<Value = AnyMachine> {
    let status = prop_oneof![
        3 => Just(MachineStatus::Online),
        1 => Just(MachineStatus::Connecting),
        1 => Just(MachineStatus::Offline { reason: "away".into() }),
    ];
    let claims = prop::collection::vec(prop::collection::btree_set(0..200_u16, 0..20), 0..4);
    (prop::option::of(machine()), status, claims).prop_flat_map(|(cores, status, claims)| {
        let count = cores.as_ref().map_or(0, Vec::len);
        let loads = prop_oneof![Just(count), 0..100_usize]
            .prop_flat_map(|count| prop::collection::vec(0_f32..100., count));
        (
            Just(cores),
            Just(status),
            Just(claims),
            prop::option::of(loads),
        )
    })
}

fn width() -> impl Strategy<Value = f32> {
    prop_oneof![20_f32..200., 200_f32..2000.]
}

fn at(width: f32, cores: &[Core]) -> Layout {
    layout(cores, gpui_kit::px(width))
}

proptest! {
    #[test]
    fn every_core_has_one_place_inside_the_grid(cores in machine(), width in width()) {
        let grid = at(width, &cores);
        let placed: BTreeSet<usize> = grid.cells.iter().map(|c| c.core).collect();
        prop_assert_eq!(placed.len(), cores.len());
        prop_assert_eq!(grid.cells.len(), cores.len());
        prop_assert_eq!(grid.groups.iter().map(|g| g.count).sum::<usize>(), cores.len());
        prop_assert!(f32::from(grid.size.width) <= width + 0.01);
        for (i, cell) in grid.cells.iter().enumerate() {
            prop_assert!(cell.bounds.right() <= grid.size.width);
            prop_assert!(cell.bounds.bottom() <= grid.size.height);
            for other in &grid.cells[i + 1..] {
                let overlap = cell.bounds.intersect(&other.bounds).size;
                let apart = f32::from(overlap.width) <= 0.01 || f32::from(overlap.height) <= 0.01;
                prop_assert!(apart, "{:?} and {:?}", cell, other);
            }
        }
    }

    #[test]
    fn threads_of_a_core_stay_together_and_classes_do_too(
        cores in machine(),
        width in width(),
    ) {
        let grid = at(width, &cores);
        let physical = |place: usize| cores[grid.cells[place].core].physical;
        for (place, cell) in grid.cells.iter().enumerate() {
            let after = place + 1 < grid.cells.len() && physical(place + 1) == physical(place);
            prop_assert_eq!(cell.joined.1, after);
            if after {
                let next = &grid.cells[place + 1];
                prop_assert!(next.joined.0);
                prop_assert_eq!(cell.bounds.top(), next.bounds.top());
                prop_assert!(f32::from(next.bounds.left() - cell.bounds.right()) < 1.5);
            }
        }
        let mut runs: Vec<u16> = (0..grid.cells.len()).map(physical).collect();
        runs.dedup();
        prop_assert_eq!(runs.len(), runs.iter().collect::<BTreeSet<_>>().len());
        let mut classes: Vec<_> = grid.cells.iter().map(|c| cores[c.core].class).collect();
        classes.dedup();
        prop_assert_eq!(classes.len(), grid.groups.len());
    }

    #[test]
    fn the_pointer_and_the_arrows_reach_every_core(cores in machine(), width in width()) {
        let grid = at(width, &cores);
        let last = grid.cells.len() - 1;
        for (place, cell) in grid.cells.iter().enumerate() {
            prop_assert_eq!(grid.hit(cell.bounds.center()), Some(place));
            prop_assert_eq!(grid.nearest(cell.bounds.center()), Some(place));
            prop_assert_eq!(grid.step(place, Step::Right), (place + 1).min(last));
            prop_assert_eq!(grid.step(place, Step::Left), place.saturating_sub(1));
            let (up, down) = (grid.step(place, Step::Up), grid.step(place, Step::Down));
            let top = |place: usize| grid.cells[place].bounds.top();
            prop_assert!(up == place || top(up) < top(place));
            prop_assert!(down == place || top(down) > top(place));
        }
    }

    #[test]
    fn a_drag_selects_whole_free_cores_between_its_ends(
        cores in machine(),
        width in width(),
        (from, to, further) in any::<(prop::sample::Index, prop::sample::Index, prop::sample::Index)>(),
        taken in prop::collection::btree_set(0..200_usize, 0..40),
    ) {
        let grid = at(width, &cores);
        let count = grid.cells.len();
        let (from, to, further) = (from.index(count), to.index(count), further.index(count));
        let free = |core: usize| !taken.contains(&core);
        let selected = grid.select(from, to, free);

        prop_assert_eq!(&selected, &grid.select(to, from, free), "either direction");
        prop_assert!(selected.iter().all(|place| free(grid.cells[*place].core)));
        // Both ends' siblings come along, unless somebody has them, and nothing else.
        let physical = |place: usize| cores[grid.cells[place].core].physical;
        for (place, cell) in grid.cells.iter().enumerate() {
            let between = (from.min(to)..=from.max(to)).contains(&place);
            let sibling = physical(place) == physical(from) || physical(place) == physical(to);
            prop_assert_eq!(selected.contains(&place), free(cell.core) && (between || sibling));
        }
        // Dragging on never lets go of what is behind.
        if (from <= to) == (to <= further) {
            let more = grid.select(from, further, free);
            prop_assert!(selected.iter().all(|place| more.contains(place)));
        }
    }

    #[test]
    fn the_parts_of_a_core_add_up_to_its_load(
        cores in machine(),
        loads in prop::collection::vec(0_f32..100., 800),
        shares in prop::collection::vec((0..800_u16, 0_f32..140.), 0..60),
        mac in any::<bool>(),
    ) {
        let agents = [AgentId::new(), AgentId::new(), AgentId::new()];
        let info = info(cores.clone(), mac);
        let sample = MachineSample {
            agents: agents
                .iter()
                .enumerate()
                .map(|(i, agent)| AgentLoad {
                    agent: *agent,
                    cpu_percent: 0.,
                    memory_bytes: 0,
                    processes: 1,
                    cores: shares.iter().skip(i).step_by(3).copied().collect(),
                })
                .collect(),
            ..reading(MachineId::new(), &loads[..cores.len()])
        };
        let parts = split(&info, &sample);
        prop_assert_eq!(parts.len(), cores.len());
        for (parts, load) in parts.iter().zip(&sample.cores) {
            prop_assert!((total(parts) - load).abs() < 0.1, "{:?} is not {}", parts, load);
            prop_assert!(parts.iter().all(|(_, percent)| *percent >= 0.));
            let named = parts.iter().any(|(whose, _)| matches!(whose, Whose::Agent(_)));
            prop_assert!(!(mac && named), "macOS does not say whose load it is");
        }
    }

    /// No core is counted twice and none is left out, whatever is known of its machine.
    #[test]
    fn the_totals_have_every_core_in_one_part(
        machines in prop::collection::vec(any_machine(), 0..6),
        connected in any::<bool>(),
    ) {
        let mut view = View::default();
        let (mut cores, mut reached) = (0, 0);
        for (known, status, claims, loads) in machines {
            let id = MachineId::new();
            let online = connected && status == MachineStatus::Online;
            if let Some(known) = &known {
                cores += known.len();
                reached += if online { known.len() } else { 0 };
                view.samples.entry(id).or_default().extend(loads.map(|loads| reading(id, &loads)));
            }
            for claim in claims {
                let lease = CoreLease {
                    id: LeaseId::new(),
                    machine: id,
                    agent: AgentId::new(),
                    cores: claim.into_iter().collect(),
                    reason: None,
                    since: Timestamp(0),
                    by_user: true,
                };
                view.state.leases.insert(lease.id, lease);
            }
            let machine = Machine {
                id,
                name: "m".into(),
                link: MachineLink::Local,
                accepts_jobs: true,
                info: known.map(|cores| info(cores, false)),
                status,
                harnesses: Default::default(),
            };
            view.state.machines.insert(id, machine);
        }
        let sum = Totals::of(&Fleet::of([(0, connected, &view)]));
        prop_assert_eq!(sum.cores, cores);
        prop_assert_eq!(sum.claimed + sum.used + sum.free, reached);
        prop_assert_eq!(sum.unreached, cores - reached);
        prop_assert!(sum.memory_used + sum.memory_unreached <= sum.memory);
        prop_assert!((0. ..=100.1).contains(&sum.load), "{}", sum.load);
    }
}
