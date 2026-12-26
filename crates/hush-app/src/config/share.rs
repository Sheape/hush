//! Which daemon sets up which machine. The manifest is for all of them, and every
//! machine is asked for once.

use crate::fleet::DaemonId;
use hush_core::ids::MachineId;
use std::collections::{BTreeMap, BTreeSet};

/// A daemon and the machines it knows.
#[derive(Debug, Clone)]
pub struct Known {
    pub daemon: DaemonId,
    pub online: bool,
    /// The machine it runs on.
    pub own: Option<MachineId>,
    /// The others, and whether each has a daemon of its own.
    pub others: Vec<(MachineId, bool)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shares {
    pub asked: Vec<(DaemonId, Vec<MachineId>)>,
    pub left_out: Vec<(MachineId, Why)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The daemon that would set it up cannot be reached.
    Offline(DaemonId),
    /// It has a daemon of its own that this app does not know.
    Unpaired,
}

impl Shares {
    /// A machine's own daemon wins, also while it is away: two daemons that write to one
    /// machine would take each other's work for the user's. Otherwise the first in line.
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
