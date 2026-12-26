//! Core claims. One agent holds at most one set of cores per machine, and no two agents
//! hold the same core.

use super::{Answered, Hub, tools::answer};
use hush_core::{event::Event, fleet::*, ids::*, time::Timestamp};
use hush_fleet::cores::{Hold, choose};

impl Hub {
    /// The cores an agent has claimed on a machine.
    pub(super) fn held(&self, agent: AgentId, machine: MachineId) -> Option<CoreSet> {
        let mut leases = self.state.leases.values();
        let lease = leases.find(|l| l.agent == agent && l.machine == machine);
        lease.map(|l| l.cores.clone())
    }

    /// Cores claimed by others or given to their running jobs.
    pub(super) fn taken(&self, machine: MachineId, except: Option<AgentId>) -> CoreSet {
        let leases = self.state.leases.values();
        let leases = leases.filter(|l| l.machine == machine && Some(l.agent) != except);
        let jobs = self.state.jobs.values().filter(|j| {
            j.machine == machine && !j.state.is_over() && (except.is_none() || j.agent != except)
        });
        leases
            .map(|l| &l.cores)
            .chain(jobs.filter_map(|j| j.cores.as_ref()))
            .flat_map(CoreSet::iter)
            .collect()
    }

    /// Build jobs an agent's session may run at once. Without a claim, about half of the
    /// machine, so that a build leaves room for others.
    pub(super) fn build_slots(&self, held: Option<&CoreSet>) -> usize {
        let all = std::thread::available_parallelism().map_or(4, usize::from);
        held.map_or((all / 2).max(2), CoreSet::len)
    }

    /// Record a claim, in place of the agent's earlier one there.
    pub(super) fn claim(
        &mut self,
        agent: AgentId,
        machine: MachineId,
        request: &CoreRequest,
        reason: Option<String>,
        by_user: bool,
    ) -> Result<CoreLease, String> {
        self.agent(agent).map_err(|e| e.message)?;
        let on = self.known_machine(machine).map_err(|e| e.message)?;
        let info = on.info.as_ref().ok_or_else(|| {
            format!(
                "hush has not seen the cores of {} yet. Try again soon.",
                on.name
            )
        })?;
        let mut leases = self.state.leases.values();
        let known = leases.find(|l| l.agent == agent && l.machine == machine);
        if let Some(given) = known.filter(|l| l.by_user && !by_user) {
            return Err(format!(
                "The user gave you cores {} there. Work with those.",
                given.cores
            ));
        }
        let taken = self.taken(machine, Some(agent));
        let cores =
            choose(info, &taken, request).map_err(|e| super::fleet::sentence(&e.to_string()))?;
        let lease = CoreLease {
            id: known.map_or_else(LeaseId::new, |l| l.id),
            machine,
            agent,
            cores,
            reason: reason.filter(|r| !r.trim().is_empty()),
            by_user,
            since: Timestamp::now(),
        };
        self.commit(vec![Event::Lease {
            lease: lease.clone(),
        }]);
        Ok(lease)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn claim_tool(
        &mut self,
        caller: AgentId,
        machine: Option<String>,
        count: Option<u16>,
        cores: Option<CoreSet>,
        prefer: Option<CoreClass>,
        reason: Option<String>,
        reply: Answered,
    ) {
        if self.live.get(&caller).is_none_or(|l| l.turn.is_none()) {
            // Claims are released when a turn ends, so this one would stay.
            return answer(reply, Err("You can only hold cores during a turn.".into()));
        }
        let request = match (count, cores) {
            (None, Some(cores)) => CoreRequest::Exact { cores },
            (Some(count), None) => CoreRequest::Count { count, prefer },
            _ => return answer(reply, Err("Give either `count` or `cores`.".into())),
        };
        let machine = match self.machine_named(machine.as_deref()) {
            Ok(machine) => machine,
            Err(why) => return answer(reply, Err(why)),
        };
        let lease = match self.claim(caller, machine, &request, reason, false) {
            Ok(lease) => lease,
            Err(why) => return answer(reply, Err(why)),
        };
        let here = machine == self.host.machine;
        self.hold(caller, machine, move |bound| {
            let (count, cores) = (lease.cores.len(), lease.cores);
            let effect = match (here, bound) {
                (true, true) => "Everything you run now stays on them.".to_string(),
                (true, false) => format!(
                    "This system cannot bind programs to cores, so keep to {count} parallel \
                     jobs yourself, for example with `-j{count}`."
                ),
                (false, _) => "Your jobs there use them.".to_string(),
            };
            answer(
                reply,
                Ok(format!(
                    "You hold cores {cores} until you release them or your turn ends. {effect}"
                )),
            );
        });
    }

    pub(super) fn drop_claims(&mut self, which: impl Fn(&CoreLease) -> bool) {
        let gone: Vec<_> = self.state.leases.values().filter(|l| which(l)).collect();
        let gone: Vec<_> = gone
            .into_iter()
            .map(|l| (l.id, l.agent, l.machine))
            .collect();
        for (lease, agent, machine) in gone {
            self.commit(vec![Event::LeaseReleased { lease }]);
            self.hold(agent, machine, |_| {});
        }
    }

    /// Bring a running session in line with what its agent holds, then say whether the
    /// kernel keeps it there.
    pub(super) fn hold(
        &mut self,
        agent: AgentId,
        machine: MachineId,
        then: impl FnOnce(bool) + Send + 'static,
    ) {
        let info = self
            .state
            .machines
            .get(&machine)
            .and_then(|m| m.info.as_ref());
        let enforces = info.is_some_and(|i| i.os.enforces_leases());
        let cores = self.held(agent, machine);
        let slots = self.build_slots(cores.as_ref());
        let live = self.live.get_mut(&agent);
        let live = live.filter(|l| machine == self.host.machine && l.commands.is_some());
        let Some(live) = live else {
            // Jobs there, and a session that starts later, are bound from the outset.
            return then(enforces && cores.is_some());
        };
        if let Some(jobserver) = &mut live.jobserver
            && let Err(error) = jobserver.resize(slots)
        {
            tracing::warn!(%error, "could not change an agent's build slots");
        }
        live.cores = cores.clone();
        let (scopes, scope) = (self.host.scopes.clone(), live.scope.clone());
        let pin = {
            let cores = cores.clone();
            async move { scopes.pin(&scope, cores.as_ref()).await }
        };
        self.spawn(pin, move |hub, held| {
            if hub.held(agent, machine) != cores {
                // Another claim came in between, and its pin may have been the earlier.
                return hub.hold(agent, machine, then);
            }
            if let Ok(Err(error)) = &held {
                tracing::warn!(%error, "could not bind an agent to its cores");
            }
            then(matches!(held, Ok(Ok(Hold::Bound(_)))));
        });
    }
}
