//! Comparing the manifest, the machine and the record of the last sync. Reads only.

use crate::{
    manifest::{self, Subject, Version},
    mcp,
    slot::{Held, Machine, Slot},
    source::Source,
    state::{Record, State},
    target::{Content, Target, Want},
    tree::Tree,
    versions::{self, Installer, satisfies, version_in},
};
use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_protocol::sync::{self, Action, Change, Conflict, MachinePlan, Settled};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// A plan to show, and what is needed to carry out exactly that.
pub struct Prepared {
    pub plan: MachinePlan,
    pub(crate) steps: Vec<Step>,
    /// Agrees with the manifest already: its hash, and whether hush wrote it.
    pub(crate) keep: Vec<(Slot, String, bool)>,
    /// Records of things that are gone, or no longer hush's.
    pub(crate) forget: Vec<Slot>,
    /// As it was examined. `None` if that failed.
    pub(crate) machine: Option<Machine>,
}

/// What hush's record on a machine lacks, though the plan leaves nothing to do about it.
pub struct Agreement {
    pub(crate) machine: Machine,
    /// The record as the plan found it.
    pub(crate) seen: State,
    /// `None` for what is gone.
    pub(crate) new: BTreeMap<String, Option<Record>>,
}

impl Prepared {
    /// To be recorded once the user has the plan. `None` if there is nothing new in it.
    pub fn agreement(&self) -> Option<Agreement> {
        let machine = self.machine.as_ref()?;
        let text = machine.text(&state_file(machine)).ok()?;
        let seen = text.map_or(Ok(State::default()), State::parse).ok()?;
        let keep = self.keep.iter().map(|(slot, hash, written)| {
            let id = slot.to_string();
            let record = seen.items.get(&id).cloned().unwrap_or_default();
            let new = record.agreed(hash, *written);
            (id, Some(new))
        });
        let gone = self.forget.iter().map(|slot| (slot.to_string(), None));
        // Applying cleans up after a write that was cut short, and needs to know of it.
        let cut_short = |id: &String| seen.items.get(id).is_some_and(|r| r.pending.is_some());
        let new: BTreeMap<_, _> = keep
            .chain(gone)
            .filter(|(id, new)| seen.items.get(id) != new.as_ref() && !cut_short(id))
            .collect();
        if new.is_empty() {
            return None;
        }
        let machine = Machine::new(machine.probe.clone()).ok()?;
        Some(Agreement { machine, seen, new })
    }
}

pub(crate) struct Step {
    pub change: Change,
    pub work: Work,
}

pub(crate) enum Work {
    Put {
        slot: Slot,
        want: Option<Held>,
        /// Hash of what the user was shown.
        before: Option<String>,
    },
    Run {
        command: String,
        /// Prints the version afterwards.
        check: String,
        version: Option<String>,
    },
}

/// Longest a version check may take.
pub(crate) const CHECK: Duration = Duration::from_secs(60);

/// Work out what the machine lacks. `running` names the harnesses with a live session,
/// which are not updated.
pub async fn plan(
    source: &Source,
    id: MachineId,
    name: &str,
    target: &Target,
    running: &BTreeSet<HarnessKind>,
) -> Prepared {
    let mut planner = Planner {
        source,
        target,
        running,
        owners: BTreeMap::new(),
        warnings: BTreeMap::new(),
        out: Prepared {
            plan: MachinePlan {
                machine: id,
                changes: vec![],
                error: None,
                notes: vec![],
                settled: vec![],
            },
            steps: vec![],
            keep: vec![],
            forget: vec![],
            machine: None,
        },
    };
    let result = planner.plan(name).await;
    let mut out = planner.out;
    match result {
        Ok(machine) => {
            out.machine = Some(machine);
            out.plan.changes = out.steps.iter().map(|s| s.change.clone()).collect();
            // An old block to clear away may go by the same name as the one that is wanted.
            let changes = &out.plan.changes;
            out.plan.settled.retain(|s| {
                let same =
                    |c: &Change| (c.harness, c.subject, &c.name) == (s.harness, s.subject, &s.name);
                !changes.iter().any(same)
            });
        }
        // Half a plan would look like a whole one.
        Err(error) => {
            out.plan.error = Some(error);
            out.plan.settled.clear();
        }
    }
    out
}

pub(crate) async fn read_state(target: &Target, machine: &mut Machine) -> Result<State, String> {
    let path = state_file(machine);
    machine.read(target, [(path.clone(), Want::File)]).await?;
    match machine.text(&path) {
        Ok(None) => Ok(State::default()),
        Ok(Some(text)) => State::parse(text).map_err(|e| format!("{path} is damaged: {e}")),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

pub(crate) fn state_file(machine: &Machine) -> String {
    format!("{}/applied.json", machine.places.state())
}

/// What there is to do about one slot.
enum Verdict {
    Keep,
    Forget,
    Do(Action, Option<Conflict>),
}

fn decide(want: Option<&str>, actual: Option<&str>, last: Option<&Record>) -> Verdict {
    let untouched = last.is_some_and(|l| l.hash.as_deref() == actual);
    match (want, actual, last) {
        (Some(want), Some(actual), _) if want == actual => Verdict::Keep,
        (Some(_), None, None) => Verdict::Do(Action::Create, None),
        (Some(_), None, Some(_)) => Verdict::Do(Action::Create, Some(Conflict::Removed)),
        (Some(_), Some(_), None) => Verdict::Do(Action::Change, Some(Conflict::Existing)),
        (Some(_), Some(_), Some(_)) if untouched => Verdict::Do(Action::Change, None),
        (Some(_), Some(_), Some(_)) => Verdict::Do(Action::Change, Some(Conflict::Edited)),
        (None, None, _) | (None, Some(_), None) => Verdict::Forget,
        (None, Some(_), Some(last)) if !untouched => {
            let conflict = if last.written {
                Conflict::Edited
            } else {
                Conflict::Existing
            };
            Verdict::Do(Action::Remove, Some(conflict))
        }
        // It was there before hush, and only agreed with the manifest for a while.
        (None, Some(_), Some(last)) if !last.written => {
            Verdict::Do(Action::Remove, Some(Conflict::Existing))
        }
        (None, Some(_), Some(_)) => Verdict::Do(Action::Remove, None),
    }
}

struct Planner<'a> {
    source: &'a Source,
    target: &'a Target,
    running: &'a BTreeSet<HarnessKind>,
    /// Whose instructions a file holds. Several harnesses may share one.
    owners: BTreeMap<Slot, HarnessKind>,
    warnings: BTreeMap<Slot, String>,
    out: Prepared,
}

impl Planner<'_> {
    fn note(&mut self, note: String) {
        if !self.out.plan.notes.contains(&note) {
            self.out.plan.notes.push(note);
        }
    }

    fn settle(&mut self, harness: Option<HarnessKind>, subject: sync::Subject, name: &str) {
        self.out.plan.settled.push(Settled {
            harness,
            subject,
            name: name.into(),
        });
    }

    /// Says which harnesses are `wanted` and not there. Meant for all is meant for those
    /// that are.
    fn missing(&mut self, wanted: &manifest::Harnesses, harnesses: &BTreeSet<HarnessKind>) {
        if harnesses.is_empty() {
            self.note("No harness is installed here.".into());
            return;
        }
        for kind in wanted.named().iter().filter(|k| !harnesses.contains(k)) {
            let label = kind.label();
            self.note(format!("{label} is not installed, so it gets nothing."));
        }
    }

    async fn plan(&mut self, name: &str) -> Result<Machine, String> {
        let manifest = &self.source.manifest;
        let servers = manifest.mcp.values();
        let secrets = servers.flat_map(manifest::Server::secrets).collect();
        let mut machine = Machine::new(self.target.probe(&secrets).await?)?;
        let tags = manifest.machines.get(name).map(|m| m.tags.as_slice());
        let subject = Subject {
            name,
            os: machine.probe.os,
            tags: tags.unwrap_or_default(),
        };

        let mut harnesses: BTreeSet<_> = machine.probe.binaries.keys().copied().collect();
        harnesses.extend(self.versions(&machine, &subject).await?);
        self.tools(&subject).await?;

        let state = read_state(self.target, &mut machine).await?;
        let old: Vec<Slot> = state
            .items
            .keys()
            .filter_map(|id| Slot::parse(id))
            .collect();
        let skills: BTreeMap<_, _> = self
            .source
            .skills
            .iter()
            .filter(|(name, _)| manifest.skills.wants(name, &subject))
            .collect();
        let broken = self.source.broken.iter();
        for (name, why) in broken.filter(|(name, _)| manifest.skills.wants(name, &subject)) {
            self.note(format!(
                "Skill `{}` is not handed out: {why}.",
                name.as_str()
            ));
        }

        // One round trip for everything that may matter.
        let mut needs = vec![(machine.places.skills(), Want::File)];
        for kind in &harnesses {
            needs.extend(
                machine
                    .places
                    .skill_links(*kind)
                    .map(|dir| (dir, Want::File)),
            );
            let files = machine.places.instructions(*kind);
            needs.extend(files.into_iter().map(|path| (path, Want::File)));
            let links = skills
                .keys()
                .filter(|_| machine.places.skill_links(*kind).is_some());
            let links = links.map(|name| Slot::Link(*kind, (*name).clone()));
            let servers = manifest
                .mcp
                .keys()
                .map(|name| Slot::Server(*kind, name.clone()));
            for slot in links.chain(servers) {
                needs.extend(machine.needs(&slot));
            }
        }
        let new = skills.keys().map(|name| Slot::Skill((*name).clone()));
        for slot in new.chain(old.iter().cloned()) {
            needs.extend(machine.needs(&slot));
        }
        machine.read(self.target, needs).await?;

        let mut wanted: BTreeMap<Slot, Held> = BTreeMap::new();
        for (name, tree) in &skills {
            wanted.insert(Slot::Skill((*name).clone()), Held::Tree((*tree).clone()));
        }
        for kind in &harnesses {
            self.links(*kind, &machine, &skills, &mut wanted);
            self.servers(*kind, &machine, &subject, &mut wanted);
        }
        for server in manifest.mcp.values() {
            if subject.matches(&server.targets) {
                self.missing(&server.harnesses, &harnesses);
            }
        }
        self.instructions(&mut machine, &subject, &harnesses, &mut wanted)
            .await?;

        let slots: BTreeSet<Slot> = wanted.keys().cloned().chain(old).collect();
        for slot in slots {
            // Without the harness there is nothing to compare, and no harm in its files.
            let absent = match &slot {
                Slot::Link(kind, _) | Slot::Server(kind, _) => !harnesses.contains(kind),
                _ => false,
            };
            let broken = match &slot {
                Slot::Skill(name) | Slot::Link(_, name) => self.source.broken.contains_key(name),
                _ => false,
            };
            let want = wanted.remove(&slot);
            if want.is_none() && !absent && there_anyway(&machine, &slot, &skills) {
                self.out.forget.push(slot);
            } else if !absent && !broken {
                self.compare(&machine, &state, slot, want);
            }
        }
        Ok(machine)
    }

    fn compare(&mut self, machine: &Machine, state: &State, slot: Slot, want: Option<Held>) {
        let look = match machine.look(&slot) {
            Ok(look) => look,
            Err((path, why)) => {
                let path = machine.places.show(&path);
                return self.note(format!("{path} is left alone: {why}."));
            }
        };
        let id = slot.to_string();
        let before = look.held.as_ref().map(Held::hash);
        let after = want.as_ref().map(Held::hash);
        let mut last = state.last(&id, before.as_deref());
        let mut marked = true;
        if let Slot::Skill(name) = &slot {
            let marker = format!("{}/{}/.hush", machine.places.skills(), name.as_str());
            let marker = machine
                .text(&marker)
                .ok()
                .flatten()
                .map(|m| m.trim().to_owned());
            marked = marker.is_some();
            // The folder knows what hush wrote, should the record be lost.
            last = last.or(marker.map(|hash| Record {
                hash: Some(hash),
                written: true,
                ..Record::default()
            }));
        }
        let (action, mut conflict) =
            match decide(after.as_deref(), before.as_deref(), last.as_ref()) {
                Verdict::Keep => {
                    let (subject, harness, name) = self.title(machine, &slot);
                    self.settle(harness, subject, &name);
                    let written = last.is_some_and(|l| l.written && l.hash == after);
                    return self
                        .out
                        .keep
                        .push((slot, after.unwrap_or_default(), written));
                }
                Verdict::Forget => return self.out.forget.push(slot),
                Verdict::Do(action, conflict) => (action, conflict),
            };
        // An edit that cannot be made is better known now than when it fails.
        if let Err(why) = machine.try_edit(&slot, &look, want.as_ref()) {
            let (path, name) = (machine.places.show(&look.path), slot.name());
            return self.note(format!("`{name}` cannot be changed in {path}: {why}."));
        }
        if action == Action::Remove && !marked {
            conflict = conflict.or(Some(Conflict::Existing));
        }
        let mut note = self.warnings.get(&slot).cloned();
        if let (Action::Remove, Slot::Server(kind, _), Some(entry)) = (action, &slot, &look.whole) {
            let own = mcp::own(*kind, entry);
            if !own.is_empty() {
                conflict = conflict.or(Some(Conflict::Edited));
                let own = own.join("`, `");
                note = Some(format!("Your own settings go with it: `{own}`."));
            }
        }
        let (subject, harness, name) = self.title(machine, &slot);
        let lines = |held: &Option<Held>| {
            let held = held.as_ref();
            held.map(|h| h.show(harness, want.as_ref()))
                .unwrap_or_default()
        };
        let change = Change {
            id,
            harness,
            subject,
            action,
            name,
            target: machine.places.show(&look.path),
            diff: Some(diff(&lines(&look.held), &lines(&want))),
            drifted: matches!(conflict, Some(Conflict::Edited | Conflict::Removed)),
            conflict,
            note,
        };
        let work = Work::Put { slot, want, before };
        self.out.steps.push(Step { change, work });
    }

    /// What the user knows a slot by.
    fn title(
        &self,
        machine: &Machine,
        slot: &Slot,
    ) -> (sync::Subject, Option<HarnessKind>, String) {
        let (subject, harness) = match slot {
            Slot::Skill(_) => (sync::Subject::Skill, None),
            Slot::Link(kind, _) => (sync::Subject::Skill, Some(*kind)),
            Slot::Server(kind, _) => (sync::Subject::McpServer, Some(*kind)),
            Slot::Block(path) => {
                let usual = HarnessKind::ALL.into_iter().find(|kind| {
                    let files = machine.places.instructions(*kind);
                    files.iter().any(|f| f == path)
                });
                let owner = self.owners.get(slot).copied().or(usual);
                return (sync::Subject::Instructions, owner, "Instructions".into());
            }
        };
        (subject, harness, slot.name().into())
    }

    /// Links for a harness that does not look in `~/.agents/skills`.
    fn links(
        &mut self,
        kind: HarnessKind,
        machine: &Machine,
        skills: &BTreeMap<&manifest::Name, &Tree>,
        wanted: &mut BTreeMap<Slot, Held>,
    ) {
        if machine.places.skill_links(kind).is_none() || linked_folder(machine, kind) {
            return;
        }
        for name in skills.keys() {
            let slot = Slot::Link(kind, (*name).clone());
            if there_anyway(machine, &slot, skills) {
                self.settle(Some(kind), sync::Subject::Skill, name.as_str());
            } else {
                wanted.insert(slot, Held::Link);
            }
        }
    }

    fn servers(
        &mut self,
        kind: HarnessKind,
        machine: &Machine,
        subject: &Subject,
        wanted: &mut BTreeMap<Slot, Held>,
    ) {
        for (name, server) in &self.source.manifest.mcp {
            if !subject.matches(&server.targets) || !server.harnesses.contains(kind) {
                continue;
            }
            let transport = server.on(subject);
            match mcp::render(kind, name.as_str(), transport) {
                Ok(entry) => {
                    wanted.insert(Slot::Server(kind, name.clone()), Held::Server(entry));
                }
                Err(why) => {
                    let (harness, name) = (kind.label(), name.as_str());
                    self.note(format!("{harness} does not get server `{name}`: {why}."));
                    continue;
                }
            }
            for secret in transport.secrets() {
                let name = name.as_str();
                if kind == HarnessKind::DeepSeek {
                    self.note(format!(
                        "dsh takes `{secret}` for server `{name}` from its own credentials."
                    ));
                } else if !machine.probe.set.contains(secret) {
                    self.note(format!(
                        "`{secret}` is not set here; server `{name}` needs it."
                    ));
                }
            }
        }
    }

    async fn instructions(
        &mut self,
        machine: &mut Machine,
        subject: &Subject<'_>,
        harnesses: &BTreeSet<HarnessKind>,
        wanted: &mut BTreeMap<Slot, Held>,
    ) -> Result<(), String> {
        let Some(spec) = &self.source.manifest.instructions else {
            return Ok(());
        };
        if !subject.matches(&spec.targets) {
            return Ok(());
        }
        let Some(text) = &self.source.instructions else {
            self.note(format!("{} is empty.", spec.file));
            return Ok(());
        };
        self.missing(&spec.harnesses, harnesses);
        let has_text = |machine: &Machine, path: &str| matches!(&machine.node(path).content, Content::File(b) if !b.trim_ascii().is_empty());
        let claude = machine
            .places
            .instructions(HarnessKind::ClaudeCode)
            .remove(0);
        for kind in harnesses.iter().filter(|k| spec.harnesses.contains(**k)) {
            let mut files = machine.places.instructions(*kind);
            let usual = files.pop().expect("every harness has one");
            let real = |path: &str| machine.node(path).real.clone();
            let slot = |path: &str| Slot::Block(real(path));
            if let Some(winner) = files.iter().find(|f| has_text(machine, f)) {
                self.own(slot(winner), *kind);
                continue;
            }
            if *kind == HarnessKind::OpenCode && !has_text(machine, &usual) {
                // OpenCode reads Claude Code's file as long as it has none of its own.
                let claude_kind = HarnessKind::ClaudeCode;
                if harnesses.contains(&claude_kind) {
                    if spec.harnesses.contains(claude_kind) {
                        self.note("OpenCode reads Claude Code's instructions.".into());
                        continue;
                    }
                    if has_text(machine, &claude) {
                        let warning = "OpenCode reads ~/.claude/CLAUDE.md only while it has no \
                                       file of its own; this creates one.";
                        self.warnings.insert(slot(&usual), warning.into());
                    }
                }
            }
            self.own(slot(&usual), *kind);
        }
        // Behind a link the path is another one.
        let slots = self.owners.keys();
        let needs: Vec<_> = slots.clone().flat_map(|slot| machine.needs(slot)).collect();
        machine.read(self.target, needs).await?;
        wanted.extend(slots.map(|slot| (slot.clone(), Held::Text(text.clone()))));
        Ok(())
    }

    fn own(&mut self, slot: Slot, kind: HarnessKind) {
        let owner = *self.owners.entry(slot).or_insert(kind);
        if owner != kind {
            let (label, owner) = (kind.label(), owner.label());
            self.note(format!(
                "{label} has the same instructions file as {owner}."
            ));
        }
    }

    /// Returns the harnesses that this plan installs.
    async fn versions(
        &mut self,
        machine: &Machine,
        subject: &Subject<'_>,
    ) -> Result<Vec<HarnessKind>, String> {
        let mut coming = vec![];
        for (kind, spec) in &self.source.manifest.harness {
            if !subject.matches(&spec.targets) {
                continue;
            }
            let (wanted, by) = spec.on(subject);
            let label = kind.label();
            let (installer, found) = match (machine.probe.binaries.get(kind), &wanted) {
                (Some(_), None) => {
                    self.settle(Some(*kind), sync::Subject::Harness, label);
                    continue;
                }
                (Some(binary), Some(wanted)) => {
                    let found = version_in(&binary.version);
                    if matches!(wanted, Version::Exact(v) if Some(v.as_str()) == found) {
                        self.settle(Some(*kind), sync::Subject::Harness, label);
                        continue;
                    }
                    let installer = versions::detect(*kind, binary).filter(Installer::is_plain);
                    let Some(installer) = installer else {
                        let path = machine.places.show(&binary.path);
                        let found = found.unwrap_or("of an unknown version");
                        self.note(format!(
                            "{label} {found} is left alone: hush cannot tell what installed {path}."
                        ));
                        continue;
                    };
                    (installer, Some(found.unwrap_or("unknown")))
                }
                (None, _) => match by.map(|by| versions::chosen(*kind, by)) {
                    None => {
                        self.note(format!(
                            "{label} is not installed; name an `installer` to have hush do it."
                        ));
                        continue;
                    }
                    Some(None) => {
                        self.note(format!("{label} cannot be had from the `installer` named."));
                        continue;
                    }
                    Some(Some(installer)) => (installer, None),
                },
            };
            let Some(version) = self
                .version(*kind, &installer, wanted.as_ref(), found)
                .await?
            else {
                continue;
            };
            if found.is_some() && self.running.contains(kind) {
                self.note(format!(
                    "{label} has a running session; {version} has to wait."
                ));
                continue;
            }
            let command = installer.command(&version, found.is_some());
            coming.extend(found.is_none().then_some(*kind));
            self.run_step(RunStep {
                id: format!("harness/{}", kind.slug()),
                harness: Some(*kind),
                name: label.into(),
                check: format!("{} --version", kind.binary()),
                version: Some(version),
                found: found.map(String::from),
                command,
            });
        }
        Ok(coming)
    }

    /// The version to go to, if there is reason to.
    async fn version(
        &mut self,
        kind: HarnessKind,
        installer: &Installer,
        wanted: Option<&Version>,
        found: Option<&str>,
    ) -> Result<Option<String>, String> {
        let exact = match wanted {
            Some(Version::Exact(version)) => Some(version.clone()),
            _ => None,
        };
        if exact.is_some() && !installer.only_newest() {
            return Ok(exact);
        }
        let answer = self.target.run(&installer.query(), CHECK).await?;
        let (label, by) = (kind.label(), installer.label());
        let Some(newest) = installer.newest(&answer.output) else {
            self.note(format!("{by} did not say which {label} is the newest."));
            return Ok(None);
        };
        match (exact, found) {
            (Some(exact), _) if exact != newest => {
                self.note(format!(
                    "{label} {exact} is wanted, but {by} only has {newest}."
                ));
                Ok(None)
            }
            (None, Some(found)) if !newer(&newest, found) => {
                self.settle(Some(kind), sync::Subject::Harness, label);
                Ok(None)
            }
            _ => Ok(Some(newest)),
        }
    }

    async fn tools(&mut self, subject: &Subject<'_>) -> Result<(), String> {
        for (name, tool) in &self.source.manifest.tool {
            if !subject.matches(&tool.targets) {
                continue;
            }
            let ran = self.target.run(&tool.check, CHECK).await?;
            let found = version_in(&ran.output).map(String::from);
            let installed = ran.code == Some(0);
            let name = name.as_str();
            if installed {
                let Some(wanted) = &tool.version else {
                    self.settle(None, sync::Subject::Tool, name);
                    continue;
                };
                match &found {
                    Some(found) if satisfies(found, wanted) => {
                        self.settle(None, sync::Subject::Tool, name);
                        continue;
                    }
                    None => {
                        self.note(format!("The check for `{name}` prints no version."));
                        continue;
                    }
                    _ => {}
                }
            }
            let update = tool.update.as_ref().filter(|_| installed);
            let Some(command) = update.unwrap_or(&tool.install).on(subject.os) else {
                let os = subject.os_name();
                self.note(format!("`{name}` has no command for {os} in the manifest."));
                continue;
            };
            self.run_step(RunStep {
                id: format!("tool/{name}"),
                harness: None,
                name: name.into(),
                check: tool.check.clone(),
                version: tool.version.clone(),
                found: installed.then(|| found.unwrap_or_default()),
                command: command.into(),
            });
        }
        Ok(())
    }

    fn run_step(&mut self, step: RunStep) {
        let before: Vec<_> = step.found.iter().cloned().collect();
        let after = [step.version.clone().unwrap_or_else(|| "installed".into())];
        let change = Change {
            id: step.id,
            subject: match step.harness {
                Some(_) => sync::Subject::Harness,
                None => sync::Subject::Tool,
            },
            harness: step.harness,
            action: match step.found {
                Some(_) => Action::Update,
                None => Action::Install,
            },
            name: step.name,
            target: step.command.clone(),
            diff: Some(diff(&before, &after)),
            drifted: false,
            conflict: None,
            note: None,
        };
        let work = Work::Run {
            command: step.command,
            check: step.check,
            version: step.version,
        };
        self.out.steps.push(Step { change, work });
    }
}

/// The harness's whole folder for skills is a link to the shared one.
fn linked_folder(machine: &Machine, kind: HarnessKind) -> bool {
    let real = |dir: &str| machine.node(dir).real.clone();
    let dir = machine.places.skill_links(kind);
    dir.is_some_and(|dir| real(&dir) == real(&machine.places.skills()))
}

/// The harness has the skill by other means than a link from hush.
fn there_anyway(machine: &Machine, slot: &Slot, skills: &BTreeMap<&manifest::Name, &Tree>) -> bool {
    let Slot::Link(kind, name) = slot else {
        return false;
    };
    if linked_folder(machine, *kind) {
        return true;
    }
    let ours = matches!(machine.look(slot), Ok(look) if look.held == Some(Held::Link));
    let there = &machine.node(&machine.link(*kind, name)).content;
    !ours && matches!((there, skills.get(name)), (Content::Tree(a), Some(b)) if a == *b)
}

struct RunStep {
    id: String,
    harness: Option<HarnessKind>,
    name: String,
    command: String,
    check: String,
    version: Option<String>,
    found: Option<String>,
}

/// Compares the numbers only: a release candidate counts as its release.
fn newer(a: &str, b: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> {
        let v = v.split(['-', '+']).next().unwrap_or_default();
        v.split('.').map(|n| n.parse().unwrap_or(0)).collect()
    };
    numbers(a) > numbers(b)
}

/// Every line of both sides, marked as removed, added or shared.
fn diff(before: &[String], after: &[String]) -> String {
    // common[i][j] is the most lines that before[i..] and after[j..] can share.
    let (rows, columns) = (before.len(), after.len());
    let mut common = vec![vec![0u32; columns + 1]; rows + 1];
    for i in (0..rows).rev() {
        for j in (0..columns).rev() {
            common[i][j] = match before[i] == after[j] {
                true => common[i + 1][j + 1] + 1,
                false => common[i + 1][j].max(common[i][j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = String::new();
    while i < rows || j < columns {
        let (mark, line) = if i < rows && j < columns && before[i] == after[j] {
            (i, j) = (i + 1, j + 1);
            ("  ", &before[i - 1])
        } else if j == columns || i < rows && common[i + 1][j] >= common[i][j + 1] {
            i += 1;
            ("- ", &before[i - 1])
        } else {
            j += 1;
            ("+ ", &after[j - 1])
        };
        out.extend([mark, line, "\n"]);
    }
    out
}
