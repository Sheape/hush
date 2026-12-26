//! Choosing cores for a claim, over machines of every shape.

use hush_core::fleet::*;
use hush_fleet::cores::{NoCores, choose};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

fn class() -> impl Strategy<Value = CoreClass> {
    use CoreClass::*;
    prop::sample::select(vec![Performance, Efficiency, LowPower, Uniform])
}

/// Up to 12 physical cores of 1 to 4 threads, numbered in any order.
fn machine() -> impl Strategy<Value = MachineInfo> {
    prop::collection::vec((class(), 1..=4usize), 1..12)
        .prop_flat_map(|cores| {
            let threads: Vec<usize> = cores
                .iter()
                .enumerate()
                .flat_map(|(i, c)| vec![i; c.1])
                .collect();
            (Just(cores), Just(threads).prop_shuffle())
        })
        .prop_map(|(cores, threads)| {
            let lowest = |core| threads.iter().position(|t| *t == core).unwrap() as u16;
            let one = |(index, core): (usize, &usize)| Core {
                index: index as u16,
                physical: lowest(*core),
                class: cores[*core].0,
            };
            MachineInfo {
                hostname: "m".into(),
                os: Os::Linux,
                arch: "x86_64".into(),
                cpu_model: String::new(),
                cores: threads.iter().enumerate().map(one).collect(),
                memory_bytes: 0,
            }
        })
}

fn setup() -> impl Strategy<Value = (MachineInfo, CoreSet)> {
    machine().prop_flat_map(|info| {
        let all: Vec<u16> = info.cores.iter().map(|c| c.index).collect();
        let some = prop::sample::subsequence(all.clone(), 0..=all.len());
        // Often nothing is claimed, which random subsets rarely give.
        let taken = prop_oneof![Just(vec![]), some].prop_map(CoreSet::from_iter);
        (Just(info), taken)
    })
}

/// Logical cores by physical core.
fn physical(info: &MachineInfo) -> BTreeMap<u16, BTreeSet<u16>> {
    let mut map = BTreeMap::<u16, BTreeSet<u16>>::new();
    for core in &info.cores {
        map.entry(core.physical).or_default().insert(core.index);
    }
    map
}

fn untouched(info: &MachineInfo, by: &CoreSet) -> usize {
    let free = |g: &&BTreeSet<u16>| g.iter().all(|c| !by.contains(*c));
    physical(info).values().filter(free).count()
}

fn union(a: &CoreSet, b: &CoreSet) -> CoreSet {
    a.iter().chain(b.iter()).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..Default::default() })]

    #[test]
    fn a_count_is_met_without_overlap_and_leaves_a_core(
        (info, taken) in setup(),
        count in 0..50u16,
        prefer in prop::option::of(class()),
    ) {
        let total = info.cores.len();
        let free = total - taken.len();
        match choose(&info, &taken, &CoreRequest::Count { count, prefer }) {
            Ok(got) => {
                prop_assert_eq!(got.len(), usize::from(count));
                prop_assert!(!got.overlaps(&taken));
                prop_assert!(got.iter().all(|c| usize::from(c) < total));
                prop_assert!(untouched(&info, &union(&got, &taken)) >= 1);

                // At most one core is broken up, and only when whole ones cannot do it.
                let groups = physical(&info);
                let split = groups.values().filter(|g| {
                    let mine = g.iter().filter(|c| got.contains(**c)).count();
                    let others = g.iter().any(|c| taken.contains(*c));
                    mine > 0 && mine < g.len() && !others
                });
                prop_assert!(split.count() <= 1);

                // Nothing else is used while the preferred class still has a free core to
                // spare: one may be held back.
                if let Some(prefer) = prefer {
                    let class = |c: u16| info.cores.iter().find(|x| x.index == c).unwrap().class;
                    let elsewhere = got.iter().any(|c| class(c) != prefer);
                    let used = union(&got, &taken);
                    let idle = groups.values().filter(|g| {
                        class(*g.first().unwrap()) == prefer && g.iter().all(|c| !used.contains(*c))
                    });
                    prop_assert!(!elsewhere || idle.count() <= 1);
                }
            }
            Err(NoCores::Nothing) => prop_assert_eq!(count, 0),
            Err(NoCores::TooMany { limit, .. }) => {
                prop_assert!(usize::from(count) > limit);
                prop_assert!(limit < free.max(1));
                // The limit it names is one it keeps.
                if limit > 0 {
                    let retry = CoreRequest::Count { count: limit as u16, prefer };
                    prop_assert!(choose(&info, &taken, &retry).is_ok());
                }
            }
            Err(other) => prop_assert!(false, "{}", other),
        }
    }

    #[test]
    fn exact_cores_are_given_only_if_they_exist_are_free_and_leave_a_core(
        (info, taken) in setup(),
        cores in prop::collection::btree_set(0..30u16, 0..8).prop_map(CoreSet::from_iter),
    ) {
        let total = info.cores.len() as u16;
        let allowed = !cores.is_empty()
            && cores.iter().all(|c| c < total)
            && !cores.overlaps(&taken)
            && untouched(&info, &union(&cores, &taken)) >= 1;
        let got = choose(&info, &taken, &CoreRequest::Exact { cores: cores.clone() });
        match allowed {
            true => prop_assert_eq!(got.unwrap(), cores),
            false => prop_assert!(got.is_err()),
        }
    }
}

/// The user's NUC: 4 hyperthreaded performance cores, 8 efficiency, 2 low-power.
#[test]
fn agents_share_a_hybrid_machine() {
    let core = |(index, physical, class)| Core {
        index,
        physical,
        class,
    };
    let siblings = [
        (0, 0),
        (1, 1),
        (2, 2),
        (3, 1),
        (4, 4),
        (5, 0),
        (6, 2),
        (7, 4),
    ];
    let performance = siblings.map(|(i, p)| (i, p, CoreClass::Performance));
    let efficiency = (8..16).map(|i| (i, i, CoreClass::Efficiency));
    let low = (16..18).map(|i| (i, i, CoreClass::LowPower));
    let cores = performance.into_iter().chain(efficiency).chain(low);
    let info = MachineInfo {
        hostname: "nuc".into(),
        os: Os::Linux,
        arch: "x86_64".into(),
        cpu_model: "Core Ultra 5 125H".into(),
        cores: cores.map(core).collect(),
        memory_bytes: 0,
    };
    let mut taken = CoreSet::default();
    let mut claim = |count, prefer| {
        let got = choose(&info, &taken, &CoreRequest::Count { count, prefer })?;
        taken = union(&taken, &got);
        Ok::<_, NoCores>(got.to_string())
    };
    assert_eq!(claim(4, None).unwrap(), "0-1,3,5", "two whole cores");
    assert_eq!(claim(2, Some(CoreClass::Efficiency)).unwrap(), "8-9");
    assert_eq!(claim(1, Some(CoreClass::Performance)).unwrap(), "2");
    assert_eq!(claim(2, None).unwrap(), "4,7");
    assert_eq!(
        claim(20, None).unwrap_err().to_string(),
        "cannot give 20 cores: 1 performance, 6 efficiency, 2 low-power free, and one physical \
         core always stays unclaimed, so at most 8 can be claimed now"
    );
    assert_eq!(claim(8, None).unwrap(), "6,10-16");
    assert!(claim(1, None).is_err(), "the last core stays free");
}
