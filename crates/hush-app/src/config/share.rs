use crate::fleet::DaemonId;
use hush_core::ids::MachineId;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct Known {
    pub daemon: DaemonId,
    pub online: bool,
    pub own: Option<MachineId>,
    pub others: Vec<(MachineId, bool)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shares {
    pub asked: Vec<(DaemonId, Vec<MachineId>)>,
    pub left_out: Vec<(MachineId, Why)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Offline(DaemonId),
    Unpaired,
}

impl Shares {
    pub fn new(daemons: &[Known]) -> Self {
        let mut owner: BTreeMap<MachineId, &Known> = BTreeMap::new();
        for known in daemons {
            let Some(own) = known.own else { continue };
            let kept = owner.entry(own).or_insert(known);
            if known.online && !kept.online {
                *kept = known;
            }
        }
        let mut seen = BTreeSet::new();
        let mut shares = Self::default();
        for known in daemons.iter().filter(|known| known.online) {
            let is_its = |(machine, has_daemon): &(MachineId, bool)| match owner.get(machine) {
                Some(owner) => owner.daemon == known.daemon,
                None => !has_daemon,
            };
            let machines = known.own.map(|own| (own, true)).into_iter();
            let machines = machines.chain(known.others.iter().copied()).filter(is_its);
            let machines: Vec<_> = machines
                .map(|(machine, _)| machine)
                .filter(|machine| seen.insert(*machine))
                .collect();
            if !machines.is_empty() {
                shares.asked.push((known.daemon, machines));
            }
        }
        for known in daemons {
            let machines = known.own.map(|own| (own, true)).into_iter();
            for (machine, _) in machines.chain(known.others.iter().copied()) {
                if seen.insert(machine) {
                    let why = match owner.get(&machine) {
                        Some(owner) => Why::Offline(owner.daemon),
                        None if known.online => Why::Unpaired,
                        None => Why::Offline(known.daemon),
                    };
                    shares.left_out.push((machine, why));
                }
            }
        }
        shares
    }
}
