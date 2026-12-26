//! The plans on screen and what the user decided about them.

use crate::fleet::DaemonId;
use hush_core::ids::MachineId;
use hush_protocol::sync::{Change, ChangeId, MachinePlan, Pick, Plan, PlanId};
use std::collections::BTreeSet;

/// What one daemon would do. Only the daemon that made a plan can apply it.
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub daemon: DaemonId,
    pub plan: Plan,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    shares: Vec<Share>,
    /// Machines nobody could look at, each with the reason as its error.
    left_out: Vec<MachinePlan>,
    /// Changes with a conflict that the user wants all the same.
    picked: BTreeSet<(MachineId, ChangeId)>,
}

/// What the user agreed to: these plans as they were shown, and these picks. Only
/// [`Review::accept`] makes one.
#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    orders: Vec<Order>,
    /// How many changes go to which machines. Machines without any are left out.
    pub counts: Vec<(MachineId, usize)>,
    /// Changes left out because the machine's side stays.
    pub kept: usize,
}

/// One daemon's part of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    pub daemon: DaemonId,
    pub plan: PlanId,
    pub picked: Vec<Pick>,
    pub changes: usize,
}

impl Accepted {
    pub fn total(&self) -> usize {
        self.counts.iter().map(|(_, count)| count).sum()
    }
    /// Only daemons that have something to do.
    pub fn orders(&self) -> &[Order] {
        &self.orders
    }
}

impl Review {
    pub fn new(shares: Vec<Share>, left_out: Vec<MachinePlan>) -> Self {
        Self {
            shares,
            left_out,
            picked: BTreeSet::new(),
        }
    }

    pub fn shares(&self) -> &[Share] {
        &self.shares
    }

    /// Every machine once, those left out at the end.
    pub fn machines(&self) -> impl Iterator<Item = &MachinePlan> + Clone {
        let planned = self.shares.iter().flat_map(|share| &share.plan.machines);
        planned.chain(&self.left_out)
    }

    fn find(&self, (machine, id): &(MachineId, ChangeId)) -> Option<&Change> {
        let part = self.machines().find(|part| part.machine == *machine)?;
        part.changes.iter().find(|change| change.id == *id)
    }

    /// Whether the change will be made: it has no conflict, or the user picked it.
    pub fn includes(&self, machine: MachineId, change: &Change) -> bool {
        change.conflict.is_none() || self.is_picked(machine, &change.id)
    }

    pub fn is_picked(&self, machine: MachineId, change: &ChangeId) -> bool {
        self.picked.contains(&(machine, change.clone()))
    }

    /// Only a change with a conflict in this plan can be picked.
    pub fn pick(&mut self, machine: MachineId, change: &ChangeId, wanted: bool) {
        let pick = (machine, change.clone());
        if wanted && self.find(&pick).is_some_and(|c| c.conflict.is_some()) {
            self.picked.insert(pick);
        } else {
            self.picked.remove(&pick);
        }
    }

    /// Show newer plans. A pick stays only if its change is still exactly the one the
    /// user saw.
    pub fn renew(&mut self, shares: Vec<Share>, left_out: Vec<MachinePlan>) {
        let old = std::mem::replace(self, Self::new(shares, left_out));
        let same = |pick: &&(MachineId, ChangeId)| old.find(pick) == self.find(pick);
        self.picked = old.picked.iter().filter(same).cloned().collect();
    }

    /// How many changes wait for a choice, made or not.
    pub fn conflicts(&self) -> usize {
        let changes = self.machines().flat_map(|part| &part.changes);
        changes.filter(|change| change.conflict.is_some()).count()
    }

    pub fn accept(&self) -> Accepted {
        let included = |part: &MachinePlan| {
            let changes = part.changes.iter();
            changes.filter(|c| self.includes(part.machine, c)).count()
        };
        let orders = self.shares.iter().map(|share| {
            let machines = &share.plan.machines;
            let is_its = |machine| machines.iter().any(|part| part.machine == machine);
            let picked = self.picked.iter().filter(|(machine, _)| is_its(*machine));
            Order {
                daemon: share.daemon,
                plan: share.plan.id.clone(),
                picked: picked
                    .map(|(machine, change)| Pick {
                        machine: *machine,
                        change: change.clone(),
                    })
                    .collect(),
                changes: machines.iter().map(included).sum(),
            }
        });
        let counts = self.machines().map(|part| (part.machine, included(part)));
        Accepted {
            orders: orders.filter(|order| order.changes > 0).collect(),
            counts: counts.filter(|(_, count)| *count > 0).collect(),
            kept: self.conflicts() - self.picked.len(),
        }
    }
}
