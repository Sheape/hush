use crate::fleet::DaemonId;
use hush_core::ids::MachineId;
use hush_protocol::sync::{ChangeId, MachinePlan, Pick, Picks, Plan, PlanId, Selection};

#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub daemon: DaemonId,
    pub plan: Plan,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    shares: Vec<Share>,
    left_out: Vec<MachinePlan>,
    picks: Picks,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    orders: Vec<Order>,
    pub counts: Vec<(MachineId, usize)>,
    pub kept: usize,
}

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
    pub fn orders(&self) -> &[Order] {
        &self.orders
    }
}

fn planned(shares: &[Share]) -> impl Iterator<Item = &MachinePlan> + Clone {
    shares.iter().flat_map(|share| &share.plan.machines)
}

impl Review {
    pub fn new(shares: Vec<Share>, left_out: Vec<MachinePlan>) -> Self {
        Self {
            shares,
            left_out,
            picks: Picks::default(),
        }
    }

    pub fn shares(&self) -> &[Share] {
        &self.shares
    }

    pub fn machines(&self) -> impl Iterator<Item = &MachinePlan> + Clone {
        planned(&self.shares).chain(&self.left_out)
    }

    pub fn selection(&self, at: usize) -> Option<Selection<'_>> {
        Some(self.picks.on(self.machines().nth(at)?))
    }

    pub fn is_picked(&self, machine: MachineId, change: &ChangeId) -> bool {
        self.picks.contains(machine, change)
    }

    pub fn pick(&mut self, machine: MachineId, change: &ChangeId, wanted: bool) {
        if let Some(part) = planned(&self.shares).find(|p| p.machine == machine) {
            self.picks.set(part, change, wanted);
        }
    }

    pub fn renew(&mut self, shares: Vec<Share>, left_out: Vec<MachinePlan>) {
        self.picks.refresh(planned(&self.shares), planned(&shares));
        self.shares = shares;
        self.left_out = left_out;
    }

    pub fn conflicts(&self) -> usize {
        let changes = self.machines().flat_map(|part| &part.changes);
        changes.filter(|change| change.conflict.is_some()).count()
    }

    pub fn accept(&self) -> Accepted {
        let mut accepted = Accepted {
            orders: vec![],
            counts: vec![],
            kept: 0,
        };
        for share in &self.shares {
            let review = self.picks.review(&share.plan);
            let changes = review.counts.iter().map(|(_, count)| count).sum();
            accepted.counts.extend(review.counts);
            accepted.kept += review.kept;
            if changes > 0 {
                accepted.orders.push(Order {
                    daemon: share.daemon,
                    plan: share.plan.id.clone(),
                    picked: review.picked,
                    changes,
                });
            }
        }
        accepted
    }
}
