//! The private folders of conversations and experiments: what there is, and what can be
//! done with one.

use crate::{
    fleet::{DaemonId, Fleet, FleetExt as _, Of},
    toast,
    ui::status::ThreadStatus,
};
use gpui_kit::*;
use hush_core::{
    agent::Agent,
    ids::{AgentId, ProjectId, ThreadId},
    project::{Thread, WorkspaceKind},
    time::Timestamp,
};
use hush_protocol::Request;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

pub(in crate::workspace) struct Scratch {
    pub project: ProjectId,
    pub daemon: DaemonId,
    pub online: bool,
    pub archived: bool,
    pub title: SharedString,
    /// Without one the folder was made, but nothing was started in it.
    pub thread: Option<ThreadId>,
    pub lead: Option<AgentId>,
    pub status: ThreadStatus,
    pub at: Timestamp,
}

/// Newest first. A watch lives in such a folder too, and has a page of its own.
pub(in crate::workspace) fn all(kind: WorkspaceKind, cx: &App) -> Vec<Scratch> {
    let fleet = cx.fleet();
    let mut threads: BTreeMap<ProjectId, Option<Of<Thread>>> = fleet
        .projects()
        .filter(|p| p.workspace == Some(kind))
        .map(|p| (p.id, None))
        .collect();
    if threads.is_empty() {
        return Vec::new();
    }
    for thread in fleet.threads() {
        if let Some(newest) = threads.get_mut(&thread.project)
            && newest.is_none_or(|last| thread.updated_at > last.updated_at)
        {
            *newest = Some(thread);
        }
    }
    let mut agents: HashMap<ThreadId, Vec<&Agent>> = threads
        .values()
        .flatten()
        .filter(|t| t.watch.is_none())
        .map(|t| (t.id, Vec::new()))
        .collect();
    for agent in fleet.agents() {
        if let Some(crew) = agents.get_mut(&agent.thread) {
            crew.push(agent.it);
        }
    }
    let mut all: Vec<Scratch> = fleet
        .projects()
        .filter(|project| project.workspace == Some(kind))
        .filter_map(|project| {
            let thread = threads[&project.id];
            if thread.is_some_and(|thread| thread.watch.is_some()) {
                return None;
            }
            let crew = thread.and_then(|thread| agents.get(&thread.id));
            Some(Scratch {
                project: project.id,
                daemon: project.daemon,
                online: project.online,
                archived: project.archived || thread.is_some_and(|thread| thread.archived),
                title: thread
                    .map_or(&project.name, |thread| &thread.it.title)
                    .clone()
                    .into(),
                thread: thread.map(|thread| thread.id),
                lead: thread.map(|thread| thread.lead),
                status: ThreadStatus::sum(crew.into_iter().flatten().copied()),
                at: thread.map_or(project.created_at, |thread| thread.updated_at),
            })
        })
        .collect();
    all.sort_by_key(|it| Reverse((it.at, it.project)));
    all
}

/// The thread last used in a folder.
pub(in crate::workspace) fn thread_in(fleet: &Fleet, project: ProjectId) -> Option<ThreadId> {
    let threads = fleet.threads().filter(|thread| thread.project == project);
    threads.max_by_key(|thread| thread.updated_at).map(|t| t.id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workspace) enum Change {
    Experiment,
    Keep,
    PutAway,
    BringBack,
}

impl Change {
    fn requests(self, project: ProjectId, cx: &App) -> Vec<Request> {
        let set = |kind| vec![Request::SetWorkspace { project, kind }];
        let archive = |archived| Request::UpdateProject {
            project,
            name: None,
            trusted: None,
            archived: Some(archived),
        };
        match self {
            Self::Experiment => set(Some(WorkspaceKind::Experiment)),
            Self::Keep => set(None),
            Self::PutAway => vec![archive(true)],
            Self::BringBack => {
                let fleet = cx.fleet();
                let threads = fleet.threads();
                let hidden = threads.filter(|t| t.project == project && t.archived);
                let shown = hidden.map(|thread| Request::UpdateThread {
                    thread: thread.id,
                    title: None,
                    archived: Some(false),
                    links: None,
                });
                [archive(false)].into_iter().chain(shown).collect()
            }
        }
    }

    fn done(self, working: bool) -> &'static str {
        match (self, working) {
            (Self::Experiment, _) => "Now an experiment. It is listed under Experiments.",
            (Self::Keep, _) => "Kept as a project. Its folder stays where it is.",
            (Self::PutAway, true) => "Put away. Its agents go on working.",
            (Self::PutAway, false) => "Put away. Its folder stays as it is.",
            (Self::BringBack, _) => "It is back",
        }
    }
}

/// Asks for it at once. The task says how it went, and is true if all of it was done.
pub(in crate::workspace) fn change(project: ProjectId, change: Change, cx: &mut App) -> Task<bool> {
    let found = {
        let fleet = cx.fleet();
        let working = thread_in(&fleet, project)
            .is_some_and(|thread| ThreadStatus::of(&fleet, thread).is_active());
        fleet.project(project).map(|p| (p.daemon, working))
    };
    let Some((daemon, working)) = found else {
        toast::failed("Its folder is gone.", cx);
        return Task::ready(false);
    };
    let requests = change.requests(project, cx);
    let answers: Vec<_> = requests.into_iter().map(|r| cx.call(daemon, r)).collect();
    cx.spawn(async move |cx| {
        for answer in answers {
            if let Err(failure) = answer.await {
                cx.update(|cx| toast::failed(failure.message, cx));
                return false;
            }
        }
        cx.update(|cx| toast::done(change.done(working), cx));
        true
    })
}

/// What a new folder is called: the first line of what it is for.
pub(in crate::workspace) fn name(prompt: &str) -> String {
    const MOST: usize = 60;
    let clean = |line: &str| {
        let words = line.split(|c: char| c.is_whitespace() || c.is_control());
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        words.join(" ")
    };
    let mut lines = prompt.lines().map(clean);
    let line = lines.find(|line| !line.is_empty());
    let line = line.unwrap_or_else(|| "Untitled".into());
    if line.chars().count() <= MOST {
        return line;
    }
    let start: String = line.chars().take(MOST - 1).collect();
    format!("{}…", start.trim_end())
}
