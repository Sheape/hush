//! The same harness versions, skills, MCP servers and tools on every machine.

use super::{Answered, Hub, Msg, caught, fleet::sentence};
use hush_core::{
    event::Event, fleet::MachineLink, harness::HarnessKind, ids::*, sync::StepState,
    time::Timestamp,
};
use hush_fleet::ssh::Host;
use hush_harness::Command;
use hush_protocol::{ErrorCode, Failure, Request, Response, sync};
use hush_sync::{Manifest, ManifestError, Prepared, Source, Target};
use std::{collections::BTreeSet, io, path::Path};
use tokio::task::JoinSet;

#[derive(Default)]
pub(super) struct Config {
    /// The latest plan. Only what the user saw is ever applied.
    plan: Option<(sync::PlanId, Vec<Planned>)>,
    /// Harnesses on this machine that are being replaced right now.
    pub updating: BTreeSet<HarnessKind>,
    /// Turns whose session starts once that is over.
    pub held: Vec<(AgentId, TurnId, Command)>,
}

struct Planned {
    prepared: Prepared,
    target: Target,
    machine: MachineId,
}

const MANIFEST: &str = "fleet.toml";

fn failed(why: impl Into<String>) -> Failure {
    Failure::new(ErrorCode::Failed, why)
}

impl Hub {
    pub(super) fn config_call(&mut self, request: Request, reply: Answered) {
        let outcome = match request {
            Request::GetManifest => self.manifest(),
            Request::SetManifest { toml, base } => self.set_manifest(&toml, base.as_deref()),
            Request::ImportManifest { machine } => return self.import_manifest(machine, reply),
            Request::GetConfiguration => return self.configuration(reply),
            Request::PlanSync {
                machines,
                configuration,
            } => return self.plan_sync(machines, configuration, reply),
            Request::ApplySync { plan, picked } => return self.apply_sync(plan, picked, reply),
            _ => Err(Failure::new(
                ErrorCode::Unsupported,
                "This daemon does not know that request.",
            )),
        };
        let _ = reply.send(outcome);
    }

    fn manifest(&self) -> Result<Response, Failure> {
        let path = self.host.config_dir.join(MANIFEST);
        let toml = match std::fs::read_to_string(&path) {
            Ok(toml) => toml,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(failed(format!("{}: {e}", path.display()))),
        };
        let revision = revision(&toml);
        Ok(Response::Manifest { toml, revision })
    }

    /// `base` is the revision the user edited. The file may have changed since, in an
    /// editor or from another device.
    fn set_manifest(&self, toml: &str, base: Option<&str>) -> Result<Response, Failure> {
        Manifest::parse(toml).map_err(invalid)?;
        let Response::Manifest { revision: now, .. } = self.manifest()? else {
            unreachable!("it returns the manifest")
        };
        if base.is_some_and(|base| base != now) {
            let why = "The configuration was changed elsewhere meanwhile. Load it again.";
            return Err(Failure::new(ErrorCode::Conflict, why));
        }
        let dir = &self.host.config_dir;
        let write = || {
            std::fs::create_dir_all(dir)?;
            // Many people keep their configuration elsewhere and link to it. A file can only
            // be renamed within a file system, so the new one is written over there.
            let path = dir.join(MANIFEST);
            let path = path.canonicalize().unwrap_or(path);
            let fresh = path.with_file_name(format!(".{MANIFEST}.new"));
            std::fs::write(&fresh, toml)?;
            std::fs::rename(&fresh, path)
        };
        write().map_err(|e: io::Error| failed(format!("{}: {e}", dir.display())))?;
        self.manifest()
    }

    fn target(&self, id: MachineId) -> Result<Target, Failure> {
        let machine = self.known_machine(id)?;
        match &machine.link {
            MachineLink::Local => Ok(Target::here(&std::env::var("PATH").unwrap_or_default())),
            MachineLink::Ssh { destination, port } => Host::new(destination, *port)
                .map(Target::Ssh)
                .map_err(|e| failed(e.to_string())),
            MachineLink::Daemon { .. } => Err(failed(format!(
                "{} has its own hush daemon, which configures it. Connect to that one.",
                machine.name
            ))),
        }
    }

    /// Harnesses that must not be replaced, because they have a session there.
    fn in_use(&self, machine: MachineId) -> BTreeSet<HarnessKind> {
        // A session that was closed can take a moment to end.
        let ending = self.ending.iter().filter(|(_, task)| !task.is_finished());
        let sessions = self.live.keys().chain(ending.map(|(id, _)| id));
        let here = sessions.filter(|_| machine == self.host.machine);
        let agents = here.filter_map(|id| self.state.agents.get(id));
        agents.map(|a| a.spec.harness).collect()
    }

    fn import_manifest(&mut self, machine: MachineId, reply: Answered) {
        let target = match self.target(machine) {
            Ok(target) => target,
            Err(e) => return drop(reply.send(Err(e))),
        };
        let name = self.state.machines[&machine].name.clone();
        let dir = self.host.config_dir.clone();
        let work = async move {
            let import = hush_sync::import(&target, &name).await;
            let import = import.map_err(|e| failed(sentence(&e)))?;
            let saved = import.save(&dir);
            saved.map_err(|e| failed(format!("{}: {e}", dir.display())))?;
            let notes = import.notes;
            Ok(Response::Imported { notes })
        };
        self.spawn(work, |_, outcome| drop(reply.send(outcome.flatten())));
    }

    fn configuration(&self, reply: Answered) {
        let dir = self.host.config_dir.clone();
        let work = move || load(&dir)?.hand_over().map_err(invalid);
        self.spawn_blocking(work, |_, outcome| {
            let _ = reply.send(outcome.flatten().map(Response::Configuration));
        });
    }

    fn plan_sync(
        &mut self,
        mut machines: Vec<MachineId>,
        configuration: Option<sync::Configuration>,
        reply: Answered,
    ) {
        if machines.is_empty() {
            let all = self.state.machines.values();
            // Their own daemons do that.
            let all = all.filter(|m| !matches!(m.link, MachineLink::Daemon { .. }));
            machines = all.map(|m| m.id).collect();
        }
        let mut wanted = vec![];
        for id in machines {
            match self.target(id) {
                Ok(target) => {
                    let name = self.state.machines[&id].name.clone();
                    wanted.push((id, name, target, self.in_use(id)));
                }
                Err(e) => return drop(reply.send(Err(e))),
            }
        }
        let dir = self.host.config_dir.clone();
        let source = move || match configuration {
            Some(configuration) => Source::receive(configuration).map_err(invalid),
            None => load(&dir),
        };
        self.spawn(plan(source, wanted), move |hub, planned| {
            let outcome = planned.flatten().map(|planned| {
                let id = uuid::Uuid::new_v4().simple().to_string();
                let machines = planned.iter().map(|p| p.prepared.plan.clone()).collect();
                hub.config.plan = Some((id.clone(), planned));
                Response::SyncPlan(sync::Plan { id, machines })
            });
            let made = outcome.is_ok();
            // With nobody there to see the plan, nothing is written either.
            if reply.send(outcome).is_ok() && made {
                hub.record_agreement();
            }
        });
    }

    /// Note down on each machine what a plan found to agree with the manifest.
    fn record_agreement(&self) {
        for planned in self.config.plan.iter().flat_map(|(_, planned)| planned) {
            let Some(agreement) = planned.prepared.agreement() else {
                continue;
            };
            let target = planned.target.clone();
            self.tasks.spawn(async move {
                if let Err(error) = agreement.record(&target).await {
                    tracing::warn!(%error, "could not record what agrees with the manifest");
                }
            });
        }
    }

    fn apply_sync(&mut self, id: sync::PlanId, picked: Vec<sync::Pick>, reply: Answered) {
        let latest = self.state.sync.as_ref();
        if latest.is_some_and(|run| run.ended_at.is_none()) || !self.config.updating.is_empty() {
            let why = "hush is still applying a plan. Wait until that is done.";
            return drop(reply.send(Err(Failure::new(ErrorCode::Busy, why))));
        }
        let Some((_, planned)) = self.config.plan.take_if(|(known, _)| *known == id) else {
            let why = "This plan is out of date. Make a new one and look at it first.";
            return drop(reply.send(Err(Failure::new(ErrorCode::Outdated, why))));
        };
        let mut steps = vec![];
        let mut work = JoinSet::new();
        for planned in planned {
            let machine = planned.machine;
            let running = self.in_use(machine);
            let mine = picked.iter().filter(|p| p.machine == machine);
            let mine: BTreeSet<_> = mine.map(|p| p.change.clone()).collect();
            let changes = &planned.prepared.plan.changes;
            let chosen = |c: &sync::Change| c.conflict.is_none() || mine.contains(&c.id);
            steps.extend(changes.iter().map(|c| step(machine, c, chosen(c))));
            let here = machine == self.host.machine;
            if here {
                let changes = changes.iter().filter(|c| chosen(c));
                let harnesses = changes.filter(|c| c.subject == sync::Subject::Harness);
                let harnesses = harnesses.filter_map(|c| c.harness);
                self.config.updating = harnesses.filter(|h| !running.contains(h)).collect();
            }
            let inbox = self.inbox.clone();
            let tell = move |change: &sync::ChangeId, state| {
                let change = change.clone();
                let work = move |hub: &mut Hub| hub.step_is(machine, &change, state);
                let _ = inbox.send(Msg::Then(Box::new(work)));
            };
            let applied = tokio::spawn(async move {
                let Planned {
                    prepared, target, ..
                } = planned;
                hush_sync::apply(prepared, &target, &mine, &running, tell).await
            });
            let inbox = self.inbox.clone();
            work.spawn(async move {
                let bug = caught(applied).await.err();
                let work = move |hub: &mut Hub| {
                    if let Some(bug) = bug {
                        hub.give_up(machine, &bug.message);
                    }
                    if here {
                        // Agents here need not wait for the other machines.
                        hub.updated();
                    }
                };
                let _ = inbox.send(Msg::Then(Box::new(work)));
            });
        }
        let run = sync::Run {
            plan: id,
            started_at: Timestamp::now(),
            ended_at: None,
            interrupted: false,
            steps,
        };
        // In this order: clients look for the run once they have the answer.
        self.commit(vec![Event::Sync { run }]);
        let _ = reply.send(Ok(Response::Done));
        self.spawn(work.join_all(), |hub, _| {
            hub.edit_run(|run| run.ended_at = Some(Timestamp::now()));
        });
    }

    fn edit_run(&mut self, edit: impl FnOnce(&mut sync::Run)) {
        let Some(mut run) = self.state.sync.clone() else {
            return;
        };
        edit(&mut run);
        if self.state.sync.as_ref() != Some(&run) {
            self.commit(vec![Event::Sync { run }]);
        }
    }

    fn step_is(&mut self, machine: MachineId, change: &sync::ChangeId, state: StepState) {
        self.edit_run(|run| {
            let mut steps = run.steps.iter_mut();
            let step = steps.find(|s| s.machine == machine && s.change == *change);
            if let Some(step) = step {
                step.state = state;
            }
        });
    }

    fn give_up(&mut self, machine: MachineId, reason: &str) {
        self.edit_run(|run| {
            let steps = run.steps.iter_mut().filter(|s| s.machine == machine);
            for step in steps.filter(|s| !s.state.is_over()) {
                let reason = reason.into();
                step.state = StepState::Failed { reason };
            }
        });
    }

    /// Nobody carries on where the last daemon stopped: the user looks at a new plan first.
    pub(super) fn pick_up_run(&mut self) {
        self.edit_run(|run| {
            if run.ended_at.is_some() {
                return;
            }
            run.ended_at = Some(Timestamp::now());
            run.interrupted = true;
            for step in &mut run.steps {
                step.state = match step.state {
                    StepState::Running => StepState::Failed {
                        reason: "hush stopped in the middle of this. Make a new plan to see \
                                 what is left to do."
                            .into(),
                    },
                    StepState::Waiting => StepState::Skipped {
                        reason: "hush stopped before it got to this.".into(),
                    },
                    _ => continue,
                };
            }
        });
    }

    /// The harnesses here may have been replaced. Look at them, then start what waited.
    fn updated(&mut self) {
        self.spawn(self.probes(), |hub, found| {
            hub.config.updating.clear();
            if let Ok(found) = found {
                hub.set_harnesses(found);
            }
            for (agent, turn, first) in std::mem::take(&mut hub.config.held) {
                hub.open(agent, turn, first);
            }
        });
    }
}

fn step(machine: MachineId, change: &sync::Change, chosen: bool) -> sync::Step {
    sync::Step {
        machine,
        change: change.id.clone(),
        harness: change.harness,
        subject: change.subject,
        action: change.action,
        name: change.name.clone(),
        target: change.target.clone(),
        state: match chosen {
            true => StepState::Waiting,
            false => StepState::Skipped {
                reason: "You left this as it is.".into(),
            },
        },
    }
}

type Wanted = (MachineId, String, Target, BTreeSet<HarnessKind>);

async fn plan(
    source: impl FnOnce() -> Result<Source, Failure> + Send + 'static,
    wanted: Vec<Wanted>,
) -> Result<Vec<Planned>, Failure> {
    let source = tokio::task::spawn_blocking(source).await;
    let source = source.map_err(|_| failed("Could not read the configuration."))??;
    let source = std::sync::Arc::new(source);
    let mut work = JoinSet::new();
    for (place, (machine, name, target, running)) in wanted.into_iter().enumerate() {
        let source = source.clone();
        work.spawn(async move {
            let prepared = hush_sync::plan(&source, machine, &name, &target, &running).await;
            let planned = Planned {
                prepared,
                target,
                machine,
            };
            (place, planned)
        });
    }
    let mut planned = work.join_all().await;
    planned.sort_by_key(|(place, _)| *place);
    Ok(planned.into_iter().map(|(_, p)| p).collect())
}

fn load(dir: &Path) -> Result<Source, Failure> {
    if !dir.join(MANIFEST).exists() {
        let why = "There is no configuration yet. Import one from a machine or write it.";
        return Err(Failure::new(ErrorCode::NotFound, why));
    }
    Source::load(dir).map_err(invalid)
}

fn invalid(error: ManifestError) -> Failure {
    Failure::new(ErrorCode::Invalid, at_line(&error))
}

fn at_line(error: &ManifestError) -> String {
    match error.line {
        Some(line) => format!("Line {line}: {}", error.message),
        None => sentence(&error.message),
    }
}

/// Changes with every edit. An empty one stands for no file.
fn revision(toml: &str) -> String {
    match toml {
        "" => String::new(),
        toml => uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, toml.as_bytes()).to_string(),
    }
}
