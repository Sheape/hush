//! Machines: adding them, and keeping an eye on their load.

use super::{Answered, ConnId, Hub, Msg, tools::answer};
use crate::machine;
use hush_core::{
    event::Event,
    fleet::{CoreClass, CoreSet, Machine, MachineLink, MachineSample, MachineStatus},
    ids::*,
};
use hush_fleet::{
    sample::{Reading, Root, SampleError, Sampler},
    ssh::Host,
    tailnet::Tailscale,
};
use hush_protocol::*;
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch, task::JoinSet, time::Instant};

/// Load is never stored. The hub keeps the latest sample of each machine.
#[derive(Default)]
pub(super) struct Fleet {
    samplers: HashMap<MachineId, Watcher>,
    started: u64,
    samples: HashMap<MachineId, MachineSample>,
}

struct Watcher {
    /// Tells it apart from an earlier one of the same machine, whose last reading may
    /// still be on its way.
    number: u64,
    /// Dropping it ends the sampler.
    wanted: watch::Sender<Wanted>,
}

/// What a sampler should do.
#[derive(Clone, PartialEq, Default)]
struct Wanted {
    /// Someone looks at the fleet right now.
    watched: bool,
    roots: Vec<Root>,
}

const WATCHED: Duration = Duration::from_secs(1);
/// Enough to notice that a machine went away and to pick one for a job.
const UNWATCHED: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(5);

impl Hub {
    pub(super) fn fleet_call(&mut self, conn: ConnId, request: Request, reply: Answered) {
        let outcome = match request {
            Request::WatchFleet { on } => {
                self.watch_fleet(conn, on);
                Ok(Response::Done)
            }
            Request::DiscoverMachines => {
                return self.spawn(discover(), |_, found| {
                    let _ = reply.send(found.flatten().map(|peers| Response::Peers { peers }));
                });
            }
            Request::AddMachine {
                name,
                link,
                accepts_jobs,
            } => return self.add_machine(name, link, accepts_jobs, reply),
            Request::UpdateMachine {
                machine,
                name,
                accepts_jobs,
            } => self.known_machine(machine).map(drop).map(|()| {
                self.edit_machine(machine, |m| {
                    let name = name.map(|n| n.trim().to_string());
                    m.name = name
                        .filter(|n| !n.is_empty())
                        .unwrap_or(std::mem::take(&mut m.name));
                    m.accepts_jobs = accepts_jobs.unwrap_or(m.accepts_jobs);
                });
                Response::Done
            }),
            Request::RemoveMachine { machine } => self.remove_machine(machine),
            Request::RemoveWorker(removal) => removal
                .validate(self.host.machine, &self.state)
                .and_then(|()| self.remove_machine(removal.machine)),
            Request::ClaimCores {
                agent,
                machine,
                request,
                reason,
            } => match self.claim(agent, machine, &request, reason, true) {
                Ok(lease) => {
                    return self.hold(agent, machine, move |enforced| {
                        let (lease, cores) = (lease.id, lease.cores);
                        let _ = reply.send(Ok(Response::Lease {
                            lease,
                            cores,
                            enforced,
                        }));
                    });
                }
                Err(why) => Err(Failure::new(ErrorCode::Conflict, why)),
            },
            Request::ReleaseCores { lease } => {
                self.drop_claims(|l| l.id == lease);
                Ok(Response::Done)
            }
            Request::RunJob(job) => self.run_job(job),
            Request::CancelJob { job } => {
                self.cancel_job(job);
                Ok(Response::Done)
            }
            Request::JobOutput { job, offset } => return self.job_output(conn, job, offset, reply),
            request => return self.config_call(request, reply),
        };
        let _ = reply.send(outcome);
    }

    pub(super) fn fleet_tool(&mut self, caller: AgentId, tool: AgentTool, reply: Answered) {
        let result = match tool {
            AgentTool::FleetStatus => Ok(self.fleet_status()),
            AgentTool::ClaimCores {
                machine,
                count,
                cores,
                prefer,
                reason,
            } => return self.claim_tool(caller, machine, count, cores, prefer, reason, reply),
            AgentTool::ReleaseCores => {
                self.drop_claims(|l| l.agent == caller && !l.by_user);
                Ok("Released.".into())
            }
            AgentTool::RunJob {
                machine,
                argv,
                count,
                fetch,
                timeout_secs,
            } => {
                return self.job_tool(caller, machine, argv, count, fetch, timeout_secs, reply);
            }
            AgentTool::StopJob { job } => match self.state.jobs.get(&job) {
                Some(j) if j.agent == Some(caller) => {
                    self.cancel_job(job);
                    Ok("Stopping it.".into())
                }
                _ => Err("You have no such job.".into()),
            },
            _ => Err("hush does not know this tool.".into()),
        };
        answer(reply, result);
    }

    // Machines -----------------------------------------------------------------------

    pub(super) fn known_machine(&self, id: MachineId) -> Result<&Machine, Failure> {
        let gone = || {
            Failure::new(
                ErrorCode::NotFound,
                "That machine is no longer in the fleet.",
            )
        };
        self.state.machines.get(&id).ok_or_else(gone)
    }

    /// The machine an agent means. Without a name, the one the agent runs on.
    pub(super) fn machine_named(&self, name: Option<&str>) -> Result<MachineId, String> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(self.host.machine);
        };
        let mut machines = self.state.machines.values();
        let is = |m: &&Machine| m.name.eq_ignore_ascii_case(name) || m.id.to_string() == name;
        machines.find(is).map(|m| m.id).ok_or_else(|| {
            let names: Vec<_> = self.state.machines.values().map(|m| &*m.name).collect();
            format!(
                "There is no machine `{name}`. There are: {}.",
                names.join(", ")
            )
        })
    }

    pub(super) fn edit_machine(&mut self, id: MachineId, change: impl FnOnce(&mut Machine)) {
        let Some(before) = self.state.machines.get(&id) else {
            return;
        };
        let mut machine = before.clone();
        change(&mut machine);
        if machine != *before {
            self.commit(vec![Event::Machine { machine }]);
        }
    }

    fn add_machine(
        &mut self,
        name: Option<String>,
        link: MachineLink,
        accepts_jobs: bool,
        reply: Answered,
    ) {
        let invalid = |why: String| Err(Failure::new(ErrorCode::Invalid, why));
        let host = match &link {
            MachineLink::Ssh { destination, port } => Host::new(destination, *port),
            _ => {
                let why = "Only machines reached over ssh can be added to a daemon. Connect to \
                           another daemon from the app.";
                return drop(reply.send(invalid(why.into())));
            }
        };
        let host = match host {
            Ok(host) => host,
            Err(e) => return drop(reply.send(invalid(e.to_string()))),
        };
        // Reached right away, so that a mistake shows while the user is looking.
        let look = async move {
            let found = machine::identify(&host).await;
            found.map_err(|e| Failure::new(ErrorCode::Failed, sentence(&e.to_string())))
        };
        self.spawn(look, move |hub, found| {
            let known = |id| hub.state.machines.get(&id);
            let outcome = match found.flatten() {
                Err(e) => Err(e),
                Ok((id, _)) if id == hub.host.machine => {
                    invalid("That is the machine this daemon runs on.".into())
                }
                // Its jobs and samples go over the link it has, which may be the better one.
                Ok((id, _)) if known(id).is_some_and(|m| m.link != link) => {
                    let known = known(id).expect("just found");
                    let why = format!(
                        "That is the same machine as {}, which hush reaches at {}. Remove that one \
                         first to use this address.",
                        known.name,
                        address(&known.link)
                    );
                    Err(Failure::new(ErrorCode::Conflict, why))
                }
                Ok((id, own_name)) => {
                    let known = known(id).cloned();
                    let name = name.map(|n| n.trim().to_string());
                    let machine = Machine {
                        id,
                        name: name
                            .filter(|n| !n.is_empty())
                            .or(known.as_ref().map(|m| m.name.clone()))
                            .unwrap_or(own_name),
                        link,
                        accepts_jobs,
                        info: known.as_ref().and_then(|m| m.info.clone()),
                        status: MachineStatus::Connecting,
                        harnesses: known.map(|m| m.harnesses).unwrap_or_default(),
                    };
                    hub.fleet.samplers.remove(&id);
                    hub.commit(vec![Event::Machine { machine }]);
                    hub.check_samplers();
                    Ok(Response::Machine { machine: id })
                }
            };
            let _ = reply.send(outcome);
        });
    }

    fn remove_machine(&mut self, id: MachineId) -> Result<Response, Failure> {
        if self.known_machine(id)?.link == MachineLink::Local {
            let why = "The machine the daemon runs on is always part of the fleet.";
            return Err(Failure::new(ErrorCode::Invalid, why));
        }
        let jobs = self.state.jobs.values().filter(|j| j.machine == id);
        let jobs: Vec<JobId> = jobs.map(|j| j.id).collect();
        jobs.into_iter().for_each(|j| self.cancel_job(j));
        self.fleet.samplers.remove(&id);
        self.fleet.samples.remove(&id);
        self.commit(vec![Event::MachineRemoved { machine: id }]);
        Ok(Response::Done)
    }

    // Load --------------------------------------------------------------------------

    fn watch_fleet(&mut self, conn: ConnId, on: bool) {
        let Some(client) = self.clients.get_mut(&conn) else {
            return;
        };
        client.fleet = on;
        if on {
            let samples: Vec<_> = self.fleet.samples.values().cloned().collect();
            for sample in samples {
                self.push_to(conn, Push::Sample { sample });
            }
        }
        self.check_samplers();
    }

    /// Have a sampler for every machine, and tell each what to look for.
    pub(super) fn check_samplers(&mut self) {
        let watched = self.clients.values().any(|c| c.fleet);
        let machines: Vec<_> = self.state.machines.values().cloned().collect();
        for machine in machines {
            let id = machine.id;
            let roots = self.roots(id);
            let wanted = Wanted { watched, roots };
            if let Some(sampler) = self.fleet.samplers.get(&id) {
                sampler.wanted.send_if_modified(|w| {
                    let differs = *w != wanted;
                    *w = wanted;
                    differs
                });
                continue;
            }
            let sampler = match machine.link {
                MachineLink::Local => Sampler::local(id),
                MachineLink::Daemon { .. } => continue,
                MachineLink::Ssh { destination, port } => match Host::new(&destination, port) {
                    Ok(host) => Sampler::ssh(id, host),
                    Err(_) => continue,
                },
            };
            let (tell, wanted) = watch::channel(wanted);
            self.fleet.started += 1;
            let number = self.fleet.started;
            let watcher = Watcher {
                number,
                wanted: tell,
            };
            self.fleet.samplers.insert(id, watcher);
            let inbox = self.inbox.clone();
            let watching = watch_machine(sampler, wanted, move |result| {
                let work = move |hub: &mut Hub| hub.sampled(id, number, result);
                inbox.send(Msg::Then(Box::new(work))).is_ok()
            });
            self.spawn(watching, move |hub, ended| {
                if ended.is_err() {
                    hub.sampler_broke(id, number);
                }
            });
        }
    }

    /// Say so, and start over with a new one in a while.
    fn sampler_broke(&mut self, id: MachineId, sampler: u64) {
        let bug = SampleError::Lost("a bug in hush, see its log".into());
        self.sampled(id, sampler, Err(bug));
        self.spawn(tokio::time::sleep(RETRY), move |hub, _| {
            if hub
                .fleet
                .samplers
                .get(&id)
                .is_some_and(|s| s.number == sampler)
            {
                hub.fleet.samplers.remove(&id);
                hub.check_samplers();
            }
        });
    }

    /// How to recognise the processes of agents on a machine.
    fn roots(&self, machine: MachineId) -> Vec<Root> {
        let agents = self.live.keys().filter_map(|id| self.state.agents.get(id));
        let agents = agents.filter(|_| machine == self.host.machine);
        let mut roots: Vec<Root> = agents
            .map(|a| Root {
                agent: a.id,
                pid: a.process.map(|p| p.pid),
                scope: Some(format!("hush-agent-{}", a.id)),
            })
            .collect();
        roots.sort_by_key(|r| r.agent);
        let jobs = self.state.jobs.values();
        let jobs = jobs.filter(|j| j.machine == machine && !j.state.is_over());
        roots.extend(jobs.filter_map(|j| {
            Some(Root {
                agent: j.agent?,
                pid: None,
                scope: Some(format!("hush-job-{}", j.id)),
            })
        }));
        roots
    }

    fn sampled(&mut self, id: MachineId, sampler: u64, result: Result<Reading, SampleError>) {
        let current = self.fleet.samplers.get(&id);
        if !current.is_some_and(|s| s.number == sampler) {
            return;
        }
        match result {
            Ok(Reading { info, mut sample }) => {
                self.edit_machine(id, |m| {
                    m.info = info.or(m.info.take());
                    m.status = MachineStatus::Online;
                });
                merge_loads(&mut sample);
                self.fleet.samples.insert(id, sample.clone());
                let watching = self.clients.iter().filter(|(_, c)| c.fleet);
                let watching: Vec<ConnId> = watching.map(|(conn, _)| *conn).collect();
                for conn in watching {
                    let sample = sample.clone();
                    self.push_to(conn, Push::Sample { sample });
                }
            }
            Err(error) if id == self.host.machine => {
                tracing::warn!(%error, "cannot measure this machine");
            }
            Err(error) => {
                self.fleet.samples.remove(&id);
                let reason = sentence(&error.to_string());
                self.edit_machine(id, |m| m.status = MachineStatus::Offline { reason });
            }
        }
    }

    /// Cores a machine probably has to spare: nobody claimed them, and they are idle.
    pub(super) fn spare(&self, machine: &Machine) -> f32 {
        let Some(info) = &machine.info else {
            return 0.0;
        };
        let all = info.cores.len() as f32;
        let busy = self.fleet.samples.get(&machine.id);
        let idle = all * (1.0 - busy.map_or(0.0, |s| s.cpu_percent) / 100.0);
        idle.min(all - self.taken(machine.id, None).len() as f32)
    }

    fn fleet_status(&self) -> String {
        let mut out = String::new();
        for machine in self.state.machines.values() {
            let here = match machine.id == self.host.machine {
                true => " (you run here)",
                false => "",
            };
            let _ = write!(out, "{}{here}: ", machine.name);
            match &machine.status {
                MachineStatus::Online => {}
                MachineStatus::Connecting => out.push_str("connecting. "),
                MachineStatus::Offline { reason } => {
                    let _ = writeln!(out, "offline. {reason}");
                    continue;
                }
            }
            let Some(info) = &machine.info else {
                out.push_str("not measured yet.\n");
                continue;
            };
            let _ = write!(
                out,
                "{:?} {}, {}, {} cores",
                info.os,
                info.arch,
                info.cpu_model,
                info.cores.len()
            );
            if let Some(s) = self.fleet.samples.get(&machine.id) {
                let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
                let _ = write!(
                    out,
                    " {:.0}% busy, {:.1} of {:.1} GiB memory free",
                    s.cpu_percent,
                    gib(s.memory_total.saturating_sub(s.memory_used)),
                    gib(s.memory_total)
                );
            }
            let jobs = match machine.accepts_jobs {
                true => "accepts jobs",
                false => "takes no jobs",
            };
            let _ = writeln!(out, ", {jobs}.");
            for (class, cores) in classes(&info.cores) {
                let _ = writeln!(out, "  {class} cores: {cores}");
            }
            for lease in self
                .state
                .leases
                .values()
                .filter(|l| l.machine == machine.id)
            {
                let agent = self.state.agents.get(&lease.agent);
                let name = agent.map_or("another agent", |a| &a.persona.name);
                let why = lease.reason.as_ref().map(|r| format!(" for {r}"));
                let why = why.unwrap_or_default();
                let _ = writeln!(out, "  cores {} are claimed by {name}{why}", lease.cores);
            }
        }
        out
    }
}

/// Take samples until the machine is removed or the hub stops.
async fn watch_machine(
    mut sampler: Sampler,
    mut wanted: watch::Receiver<Wanted>,
    report: impl Fn(Result<Reading, SampleError>) -> bool,
) {
    let mut failures = 0u32;
    loop {
        let begun = Instant::now();
        let roots = wanted.borrow_and_update().roots.clone();
        let result = sampler.next(&roots).await;
        failures = match &result {
            Ok(_) => 0,
            Err(_) => failures + 1,
        };
        if !report(result) {
            return;
        }
        loop {
            let pause = match wanted.borrow().watched {
                _ if failures > 0 => RETRY * 2u32.pow(failures.min(5) - 1),
                true => WATCHED,
                false => UNWATCHED,
            };
            tokio::select! {
                () = tokio::time::sleep_until(begun + pause) => break,
                changed = wanted.changed() => if changed.is_err() { return },
            }
        }
    }
}

/// An agent's harness and its jobs are measured apart and shown as one.
fn merge_loads(sample: &mut MachineSample) {
    let mut agents: BTreeMap<AgentId, hush_core::fleet::AgentLoad> = BTreeMap::new();
    for load in sample.agents.drain(..) {
        let Some(sum) = agents.get_mut(&load.agent) else {
            agents.insert(load.agent, load);
            continue;
        };
        sum.cpu_percent += load.cpu_percent;
        sum.memory_bytes += load.memory_bytes;
        sum.processes += load.processes;
        for (core, percent) in load.cores {
            match sum.cores.iter_mut().find(|(c, _)| *c == core) {
                Some((_, p)) => *p += percent,
                None => sum.cores.push((core, percent)),
            }
        }
        sum.cores.sort_by_key(|(core, _)| *core);
    }
    sample.agents = agents.into_values().collect();
}

fn address(link: &MachineLink) -> String {
    match link {
        MachineLink::Local => "this address".into(),
        MachineLink::Daemon { address } => address.clone(),
        MachineLink::Ssh {
            destination,
            port: None,
        } => destination.clone(),
        MachineLink::Ssh {
            destination,
            port: Some(port),
        } => format!("{destination}, port {port}"),
    }
}

fn classes(cores: &[hush_core::fleet::Core]) -> Vec<(&'static str, CoreSet)> {
    let named = [
        (CoreClass::Performance, "performance"),
        (CoreClass::Efficiency, "efficiency"),
        (CoreClass::LowPower, "low_power"),
    ];
    let of = |class| cores.iter().filter(move |c| c.class == class);
    let sets = named.map(|(class, name)| (name, of(class).map(|c| c.index).collect::<CoreSet>()));
    sets.into_iter()
        .filter(|(_, set)| !set.is_empty())
        .collect()
}

async fn discover() -> Result<Vec<Peer>, Failure> {
    let failed = |why: String| Failure::new(ErrorCode::Failed, why);
    let tailscale = Tailscale::find()
        .ok_or_else(|| failed("Tailscale is not installed on this machine.".into()))?;
    let peers = tailscale.peers().await;
    let peers = peers.map_err(|e| failed(sentence(&e.to_string())))?;
    let mut checks = JoinSet::new();
    for (place, peer) in peers.into_iter().enumerate() {
        checks.spawn(async move {
            let open = TcpStream::connect((peer.address, PORT));
            let open = tokio::time::timeout(Duration::from_secs(2), open);
            let has_daemon = peer.online && matches!(open.await, Ok(Ok(_)));
            let peer = Peer {
                name: peer.name,
                address: peer.dns_name.unwrap_or_else(|| peer.address.to_string()),
                os: peer.os,
                online: peer.online,
                owner: peer.owner,
                has_daemon,
            };
            (place, peer)
        });
    }
    let mut peers = checks.join_all().await;
    peers.sort_by_key(|(place, _)| *place);
    Ok(peers.into_iter().map(|(_, peer)| peer).collect())
}

/// Errors are worded to follow a colon. The user sees them alone.
pub(super) fn sentence(error: &str) -> String {
    let mut text = error.trim().to_string();
    // Others may begin with a name, which must stay as it is.
    let plain = ["cannot ", "lost ", "sampling ", "the ", "this "];
    if plain.iter().any(|word| text.starts_with(word)) {
        text[..1].make_ascii_uppercase();
    }
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}
