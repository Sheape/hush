//! Carrying out a plan the user has seen, and nothing else.

use crate::{
    edit::Entry,
    plan::{Agreement, CHECK, Prepared, Step, Work, read_state, state_file},
    secret,
    slot::{Held, Look, Machine, Slot},
    state::{Record, State},
    target::{Content, Item, Ran, Target, Want, Write, WriteError},
    versions::{satisfies, version_in},
};
use hush_core::harness::HarnessKind;
use hush_fleet::ssh::quote;
use hush_protocol::sync::{ChangeId, Outcome, StepState};
use serde_json::Value as Json;
use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const INSTALL: Duration = Duration::from_secs(15 * 60);
const CHANGED: &str = "This changed since the plan was made, so hush left it alone. Plan again.";

/// Carry out a plan. Changes with a conflict are left out unless they are in `picked`.
/// Worth calling for an empty plan too: it records what already agrees with the
/// manifest, so that later changes to the manifest need no questions. `tell` hears about
/// every change that is carried out, when it begins and when it is over.
pub async fn apply(
    prepared: Prepared,
    target: &Target,
    picked: &BTreeSet<ChangeId>,
    running: &BTreeSet<HarnessKind>,
    tell: impl Fn(&ChangeId, StepState),
) -> Vec<Outcome> {
    let machine_id = prepared.plan.machine;
    let selection = prepared.plan.selection(picked);
    let chosen = |step: &Step| selection.includes(&step.change);
    let (steps, declined): (Vec<_>, Vec<_>) = prepared.steps.into_iter().partition(chosen);
    let Some(machine) = prepared.machine else {
        return vec![];
    };
    let mut results: HashMap<ChangeId, Result<(), String>> = HashMap::new();
    let mut session = Session::new(target, machine);

    session.sweep().await;

    // What the plan found settled, and what is about to be written.
    let begun = session
        .record(|state| {
            for (slot, hash, written) in &prepared.keep {
                let record = state.items.entry(slot.to_string()).or_default();
                *record = record.agreed(hash, *written);
            }
            for slot in &prepared.forget {
                state.items.remove(&slot.to_string());
            }
            // The user keeps an entry that the manifest dropped: it is theirs now.
            for step in &declined {
                if let Work::Put {
                    slot, want: None, ..
                } = &step.work
                {
                    state.items.remove(&slot.to_string());
                }
            }
            for step in &steps {
                if let Work::Put {
                    slot,
                    want: Some(want),
                    ..
                } = &step.work
                {
                    let record = state.items.entry(slot.to_string()).or_default();
                    record.pending = Some(want.hash());
                }
            }
        })
        .await;
    if let Err(error) = begun {
        for step in &steps {
            let reason = error.clone();
            tell(&step.change.id, StepState::Failed { reason });
        }
        return fail_all(machine_id, steps, &error);
    }

    let mut written = vec![];
    for step in &steps {
        let id = &step.change.id;
        if matches!(step.work, Work::Run { .. })
            && step.change.harness.is_some_and(|h| running.contains(&h))
        {
            let reason = "It has a running session, so hush did not touch it.".to_string();
            results.insert(id.clone(), Err(reason.clone()));
            tell(id, StepState::Skipped { reason });
            continue;
        }
        tell(id, StepState::Running);
        let result = match &step.work {
            Work::Run {
                command,
                check,
                version,
            } => run(target, command, check, version.as_deref()).await,
            Work::Put { slot, want, before } => {
                let put = session.put(slot, want.as_ref(), before.as_deref()).await;
                if let Ok(created_file) = put {
                    let hash = want.as_ref().map(Held::hash);
                    written.push((slot.to_string(), hash, before.is_some(), created_file));
                }
                put.map(drop)
            }
        };
        let state = match &result {
            Ok(()) => StepState::Done,
            Err(reason) => StepState::Failed {
                reason: reason.clone(),
            },
        };
        tell(id, state);
        results.insert(id.clone(), result);
    }

    let ended = session
        .record(|state| {
            for (id, hash, replaced, created_file) in &written {
                match hash {
                    Some(hash) => {
                        let record = state.items.entry(id.clone()).or_default();
                        *record = Record {
                            hash: Some(hash.clone()),
                            written: !replaced || record.ours_after_change(),
                            created_file: record.created_file || *created_file,
                            pending: None,
                        };
                    }
                    None => drop(state.items.remove(id)),
                }
            }
            // What failed is as it was.
            state.items.retain(|_, record| {
                record.pending = None;
                record.hash.is_some()
            });
        })
        .await;
    if let Err(error) = ended {
        // The files are right; the next sync finds that out by itself.
        tracing::warn!(%error, "could not record what was synced");
    }

    steps
        .into_iter()
        .map(|step| Outcome {
            machine: machine_id,
            error: results.remove(&step.change.id).and_then(Result::err),
            change: step.change,
        })
        .collect()
}

impl Agreement {
    /// Note down on the machine what agrees with the manifest, so that a later change to
    /// the manifest is no conflict there. Touches nothing but hush's own record.
    pub async fn record(self, target: &Target) -> Result<(), String> {
        let mut session = Session::new(target, self.machine);
        // The oldest backup of all, so that it never pushes out one of a sync.
        session.time = 0;
        let (seen, new) = (&self.seen, &self.new);
        let update = |state: &mut State| {
            for (id, record) in new {
                // Another sync may have been here since the plan was made.
                if state.items.get(id) != seen.items.get(id) {
                    continue;
                }
                match record {
                    Some(record) => drop(state.items.insert(id.clone(), record.clone())),
                    None => drop(state.items.remove(id)),
                }
            }
        };
        session.record(update).await
    }
}

fn fail_all(machine: hush_core::ids::MachineId, steps: Vec<Step>, error: &str) -> Vec<Outcome> {
    steps
        .into_iter()
        .map(|step| Outcome {
            machine,
            change: step.change,
            error: Some(error.into()),
        })
        .collect()
}

async fn run(
    target: &Target,
    command: &str,
    check: &str,
    version: Option<&str>,
) -> Result<(), String> {
    let ran = target.run(command, INSTALL).await?;
    if ran.code != Some(0) {
        return Err(format!("`{command}` failed: {}", said(&ran)));
    }
    let now = target.run(check, CHECK).await?;
    if now.code != Some(0) {
        return Err(format!("`{command}` succeeded, but `{check}` still fails."));
    }
    let found = version_in(&now.output).unwrap_or("nothing");
    match version {
        Some(wanted) if !satisfies(found, wanted) => Err(format!(
            "`{command}` succeeded, but `{check}` says {found} instead of {wanted}. \
             Another copy may come first in PATH."
        )),
        _ => Ok(()),
    }
}

/// The working name that [`Target::write`] uses beside a path.
fn stage(path: &str) -> String {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    format!("{dir}/.hush-stage-{name}")
}

/// Why a command failed: the end of what it printed.
fn said(ran: &Ran) -> String {
    if ran.output.trim().is_empty() {
        return match ran.code {
            Some(code) => format!("it ended with code {code} and gave no reason"),
            None => "it was stopped and gave no reason".into(),
        };
    }
    let lines: Vec<_> = ran.output.lines().rev().take(5).collect();
    let lines: Vec<_> = lines.into_iter().rev().map(secret::mask).collect();
    lines.join("\n")
}

struct Session<'a> {
    target: &'a Target,
    machine: Machine,
    time: u64,
}

impl<'a> Session<'a> {
    fn new(target: &'a Target, machine: Machine) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            target,
            machine,
            time: now.map(|t| t.as_millis() as u64).unwrap_or_default(),
        }
    }

    async fn record(&mut self, change: impl Fn(&mut State)) -> Result<(), String> {
        let path = state_file(&self.machine);
        for _ in 0..5 {
            let old = read_state(self.target, &mut self.machine).await?;
            let mut new = old.clone();
            change(&mut new);
            if new == old {
                return Ok(());
            }
            match self.write_file(&path, Some(&new.text())).await {
                Err(WriteError::Changed) => continue,
                other => return other.map_err(|e| format!("{path}: {e}")),
            }
        }
        Err("Another sync keeps changing this machine.".into())
    }

    /// Remove what a sync that was cut short left beside the files it was writing.
    async fn sweep(&self) {
        let state = self.machine.text(&state_file(&self.machine)).ok().flatten();
        let state = state
            .and_then(|text| State::parse(text).ok())
            .unwrap_or_default();
        let unfinished = state
            .items
            .iter()
            .filter(|(_, record)| record.pending.is_some());
        let stages: Vec<_> = unfinished
            .filter_map(|(id, _)| self.machine.look(&Slot::parse(id)?).ok())
            .flat_map(|look| [stage(&look.path), stage(&look.node.real)])
            .filter_map(|path| quote(&path))
            .collect();
        if !stages.is_empty() {
            let command = format!("rm -rf {}", stages.join(" "));
            if let Err(error) = self.target.run(&command, CHECK).await {
                tracing::warn!(%error, "could not remove working files");
            }
        }
    }

    /// Replace the text of a file that was just read.
    async fn write_file(&self, path: &str, text: Option<&str>) -> Result<(), WriteError> {
        let node = self.machine.node(path);
        let old = match &node.content {
            Content::File(bytes) => Item::File(bytes),
            _ => Item::Nothing,
        };
        let new = text.map_or(Item::Nothing, |t| Item::File(t.as_bytes()));
        // Behind the links, so that a link into someone's dotfiles stays one.
        self.write(&node.real, old, new).await
    }

    async fn write(&self, path: &str, old: Item<'_>, new: Item<'_>) -> Result<(), WriteError> {
        let write = Write {
            path,
            old,
            new,
            state: &self.machine.places.state(),
            time: self.time,
        };
        self.target.write(write).await
    }

    /// Bring a slot from what the user was shown to what the manifest wants. Returns
    /// whether that created a file.
    async fn put(
        &mut self,
        slot: &Slot,
        want: Option<&Held>,
        before: Option<&str>,
    ) -> Result<bool, String> {
        for _ in 0..5 {
            let needs = self.machine.needs(slot);
            self.machine.read(self.target, needs).await?;
            let look = self
                .machine
                .look(slot)
                .map_err(|(path, why)| format!("{path}: {why}"))?;
            if look.held.as_ref().map(Held::hash).as_deref() != before {
                return Err(CHANGED.into());
            }
            match self.put_once(slot, want, &look).await {
                // Something else in the same file, perhaps.
                Err(WriteError::Changed) => continue,
                Err(WriteError::Failed(e)) => return Err(e),
                Ok(()) => return Ok(look.node.content == Content::Missing),
            }
        }
        Err("The file keeps changing, so hush left it alone.".into())
    }

    async fn put_once(
        &self,
        slot: &Slot,
        want: Option<&Held>,
        look: &Look,
    ) -> Result<(), WriteError> {
        let failed = WriteError::Failed;
        let edit = self.machine.try_edit(slot, look, want);
        let edit = edit.map_err(|why| {
            let path = self.machine.places.show(&look.path);
            failed(format!("{path}: {why}"))
        })?;
        if let Some((old, new)) = edit {
            return self.write_text(slot, look, &old, &new).await;
        }
        match (slot, want) {
            (Slot::Server(_, name), _) => {
                let want = match want {
                    Some(Held::Server(entry)) => Some(entry),
                    _ => None,
                };
                let whole = look.whole.as_ref();
                self.claude(name.as_str(), whole, want)
                    .await
                    .map_err(failed)
            }
            (Slot::Block(_), _) => unreachable!("a block is a part of a file"),
            (Slot::Skill(_), _) => {
                let new = match want {
                    Some(Held::Tree(tree)) => Some(tree.marked()),
                    _ => None,
                };
                let new = new.as_ref().map_or(Item::Nothing, Item::Tree);
                self.write(&look.path, old_item(look)?, new).await
            }
            (Slot::Link(_, name), _) => {
                let to = format!("{}/{}", self.machine.places.skills(), name.as_str());
                let to = self.relative(&look.path, &to).await.map_err(failed)?;
                let new = want.map_or(Item::Nothing, |_| Item::Link(&to));
                self.write(&look.path, old_item(look)?, new).await
            }
        }
    }

    async fn write_text(
        &self,
        slot: &Slot,
        look: &Look,
        old: &str,
        new: &str,
    ) -> Result<(), WriteError> {
        if old == new {
            return Ok(());
        }
        // An empty file is not nothing: OpenCode prefers it to Claude Code's.
        let path = state_file(&self.machine);
        let state = self.machine.text(&path).ok().flatten().unwrap_or_default();
        let state = State::parse(state).unwrap_or_default();
        let created = state
            .items
            .get(&slot.to_string())
            .is_some_and(|r| r.created_file);
        let new = (!(new.is_empty() && created)).then_some(new);
        self.write_file(&look.path, new).await
    }

    /// Claude Code rewrites its own file all the time, so it has to make the change.
    async fn claude(
        &self,
        name: &str,
        whole: Option<&Entry>,
        want: Option<&Entry>,
    ) -> Result<(), String> {
        let (plain, name) = (name, quote(name).ok_or("the name holds a NUL")?);
        let mut commands = vec![];
        if whole.is_some() {
            commands.push(format!("claude mcp remove --scope user {name}"));
        }
        if let Some(want) = want {
            // The user's own keys, such as timeouts, stay.
            let mut entry = whole.cloned().unwrap_or_default();
            let managed = crate::mcp::normal(HarnessKind::ClaudeCode, entry.clone());
            entry.retain(|k, _| !managed.contains_key(k));
            entry.extend(want.clone());
            let json = quote(&Json::Object(entry).to_string()).ok_or("a value holds a NUL")?;
            commands.push(format!("claude mcp add-json --scope user {name} {json}"));
        }
        let Some(whole) = whole else {
            return self.claude_mcp(&commands.join(" && ")).await;
        };
        let old = Json::Object(whole.clone()).to_string();
        let state = self.machine.places.state();
        let backup = format!("{state}/backups/{}/claude-mcp/{plain}.json", self.time);
        self.write(&backup, Item::Nothing, Item::File(old.as_bytes()))
            .await
            .map_err(|e| format!("could not keep the old entry: {e}"))?;
        let Err(why) = self.claude_mcp(&commands.join(" && ")).await else {
            return Ok(());
        };
        // It cannot replace an entry in one step, so the old one may be gone by now.
        let old = quote(&old).ok_or("a value holds a NUL")?;
        let put_back = format!("claude mcp add-json --scope user {name} {old}");
        match self.claude_mcp(&put_back).await {
            Err(e) if !e.contains("already exists") => Err(format!(
                "{why}\nThe old entry could not be put back. It is in {}.",
                self.machine.places.show(&backup)
            )),
            _ => Err(why),
        }
    }

    async fn claude_mcp(&self, command: &str) -> Result<(), String> {
        let ran = self.target.run(command, CHECK).await?;
        match ran.code {
            Some(0) => Ok(()),
            _ => Err(format!("claude mcp failed: {}", said(&ran))),
        }
    }

    /// A link text that also works when the home folder is moved or mounted elsewhere.
    async fn relative(&self, from: &str, to: &str) -> Result<String, String> {
        let parent = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
        let wanted = [(parent(from), Want::File), (parent(to), Want::File)];
        let nodes = self.target.read(&wanted).await?;
        let (from, dir) = (&nodes[0].real, &nodes[1].real);
        let split = |path: &str| -> Vec<String> {
            path.split('/')
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect()
        };
        let (from, dir) = (split(from), split(dir));
        let shared = from.iter().zip(&dir).take_while(|(a, b)| a == b).count();
        let name = to.rsplit('/').next().unwrap_or_default().to_owned();
        let up = std::iter::repeat_n("..".to_string(), from.len() - shared);
        let parts: Vec<_> = up
            .chain(dir[shared..].iter().cloned())
            .chain([name])
            .collect();
        Ok(parts.join("/"))
    }
}

fn old_item(look: &Look) -> Result<Item<'_>, WriteError> {
    if let Some(link) = &look.node.link {
        return Ok(Item::Link(link));
    }
    match &look.node.content {
        Content::Missing => Ok(Item::Nothing),
        Content::Tree(tree) => Ok(Item::Tree(tree)),
        Content::File(bytes) => Ok(Item::File(bytes)),
        Content::Folder => Err(WriteError::Failed("is a folder hush did not expect".into())),
        Content::Unreadable(why) => Err(WriteError::Failed(why.clone())),
    }
}
