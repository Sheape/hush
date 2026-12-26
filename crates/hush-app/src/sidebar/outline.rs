//! What the sidebar lists and in which order, worked out from the daemons' state. It
//! holds all that a row shows, so two equal outlines look the same and nothing needs
//! to be painted again.

use crate::{
    fleet::{Daemon, DaemonId, Fleet, Status},
    ui::status::{ThreadStatus, Tone},
};
use gpui_kit::SharedString;
use hush_core::{
    agent::{Agent, Checkout},
    fleet::Os,
    ids::{ProjectId, ThreadId},
    project::{Link, LinkKind, Thread},
    time::Timestamp,
};
use hush_net::Endpoint;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Outline {
    /// Those where a thread needs the user first, then newest activity.
    pub projects: Vec<Group>,
    /// Archived projects with all their threads, and archived threads of the others.
    pub archived: Vec<Group>,
    /// By daemon. Several of them means that it matters where a project lives.
    pub places: Vec<Place>,
}

/// A daemon's machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub daemon: DaemonId,
    pub name: SharedString,
    pub os: Option<Os>,
    pub reach: Reach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Online,
    Connecting,
    Offline,
    /// It wants to be paired again.
    Locked,
}

/// A daemon as the app knows it before it says anything about itself.
#[derive(Debug, Clone)]
pub struct Known {
    pub id: DaemonId,
    pub name: SharedString,
    pub reach: Reach,
}

impl From<&Daemon> for Known {
    fn from(daemon: &Daemon) -> Self {
        let name = match &daemon.paired {
            None => "This machine".into(),
            Some(paired) => match paired.address.parse() {
                Ok(Endpoint::Tcp { host, .. }) => host,
                _ => paired.address.clone(),
            },
        };
        Self {
            id: daemon.id,
            name: name.into(),
            reach: Reach::of(&daemon.status()),
        }
    }
}

impl Reach {
    pub fn of(status: &Status) -> Self {
        match status {
            Status::Online { .. } => Self::Online,
            Status::Connecting => Self::Connecting,
            Status::Offline { .. } => Self::Offline,
            Status::Unauthorized { .. } => Self::Locked,
        }
    }
}

/// A project, and the threads of it that belong in the same part of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: ProjectId,
    pub daemon: DaemonId,
    pub name: SharedString,
    pub archived: bool,
    /// Made for a conversation of the assistant, which is where it is shown.
    pub scratch: bool,
    /// Those that need the user first, then those at work, then newest activity.
    pub threads: Vec<Line>,
}

impl Group {
    pub fn waiting(&self) -> usize {
        self.threads.iter().filter(|t| t.needs_you()).count()
    }
    pub fn working(&self) -> usize {
        let busy = |t: &&Line| t.online && t.status.tone == Tone::Working;
        self.threads.iter().filter(busy).count()
    }
}

/// A thread.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub id: ThreadId,
    pub daemon: DaemonId,
    pub online: bool,
    pub title: SharedString,
    pub archived: bool,
    /// `since` is left out while agents work, because it changes with every step.
    pub status: ThreadStatus,
    /// Of the first agents.
    pub faces: Vec<u64>,
    pub agents: usize,
    pub branch: Option<Branch>,
    pub link: Option<(LinkKind, SharedString)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    pub name: SharedString,
    pub worktree: bool,
}

impl Line {
    /// An answer cannot reach a machine that is offline, so nothing there is urgent.
    pub fn needs_you(&self) -> bool {
        self.online && self.status.needs_you()
    }

    fn rank(&self) -> impl Ord + use<> {
        // Threads at work all count as active now. Otherwise each step of an agent
        // would send its thread to the top, and ten agents would shuffle the list.
        let since = match self.online && self.status.is_active() {
            true => Timestamp(i64::MAX),
            false => self.status.since,
        };
        (!self.needs_you(), Reverse(since), Reverse(self.id))
    }
}

impl Outline {
    /// `held` is what the pointer is over: what it lists keeps its order, and what is
    /// new goes to the end of its project.
    pub fn of(fleet: &Fleet, daemons: &[Known], held: Option<&Self>) -> Self {
        let mut agents: HashMap<ThreadId, Vec<&Agent>> = HashMap::new();
        for agent in fleet.agents() {
            agents.entry(agent.thread).or_default().push(agent.it);
        }
        let asked: HashSet<ThreadId> = fleet.requests().map(|r| r.thread).collect();

        let mut current: HashMap<ProjectId, Group> = HashMap::new();
        let mut archived: HashMap<ProjectId, Group> = HashMap::new();
        for project in fleet.projects() {
            let part = match project.archived {
                true => &mut archived,
                false => &mut current,
            };
            let group = Group {
                id: project.id,
                daemon: project.daemon,
                name: project.name.clone().into(),
                archived: project.archived,
                scratch: project.workspace.is_some(),
                threads: Vec::new(),
            };
            part.insert(project.id, group);
        }
        for thread in fleet.threads() {
            let agents = agents.remove(&thread.id).unwrap_or_default();
            let mut line = line(&thread, agents, asked.contains(&thread.id));
            line.daemon = thread.daemon;
            line.online = thread.online;
            let project = fleet.project(thread.project);
            let away = thread.archived || project.is_some_and(|p| p.archived);
            let part = if away { &mut archived } else { &mut current };
            let group = part.entry(thread.project).or_insert_with(|| Group {
                id: thread.project,
                daemon: thread.daemon,
                name: project.map_or("Unknown project".into(), |p| p.name.clone().into()),
                archived: false,
                scratch: false,
                threads: Vec::new(),
            });
            group.threads.push(line);
        }
        Self {
            projects: ordered(current, held.map(|held| &held.projects)),
            archived: ordered(archived, held.map(|held| &held.archived)),
            places: places(fleet, daemons),
        }
    }

    /// Those of the rail.
    pub fn folders(&self) -> impl Iterator<Item = &Group> {
        self.projects.iter().filter(|group| !group.scratch)
    }

    pub fn place(&self, daemon: DaemonId) -> Option<&Place> {
        self.places.iter().find(|place| place.daemon == daemon)
    }

    pub fn threads(&self) -> impl Iterator<Item = &Line> {
        let groups = self.projects.iter().chain(&self.archived);
        groups.flat_map(|group| &group.threads)
    }

    pub fn thread(&self, id: ThreadId) -> Option<&Line> {
        self.threads().find(|line| line.id == id)
    }

    pub fn project_of(&self, thread: ThreadId) -> Option<&Group> {
        let mut groups = self.projects.iter().chain(&self.archived);
        groups.find(|group| group.threads.iter().any(|line| line.id == thread))
    }
}

fn line(thread: &Thread, mut agents: Vec<&Agent>, asked: bool) -> Line {
    let mut status = ThreadStatus::sum(agents.iter().copied());
    if asked {
        status.tone = Tone::Waiting;
    }
    if status.is_active() {
        status.since = Timestamp::default();
    } else if agents.is_empty() {
        status.since = thread.updated_at;
    }
    // Never by what they are doing, or the faces would change places.
    agents.sort_by_key(|a| (a.id != thread.lead, a.parent.is_some(), a.id));
    Line {
        id: thread.id,
        daemon: DaemonId::LOCAL,
        online: true,
        title: match thread.title.trim() {
            "" => "Untitled".into(),
            title => title.replace(['\n', '\r'], " ").into(),
        },
        archived: thread.archived,
        status,
        faces: agents
            .iter()
            .take(3)
            .map(|a| a.persona.avatar_seed)
            .collect(),
        agents: agents.len(),
        branch: branch(&agents),
        link: thread
            .links
            .first()
            .map(|l| (l.kind(), short(l, thread.links.len()))),
    }
}

/// Where the thread's own agents work. Subagents' worktrees are their parents' affair.
fn branch(agents: &[&Agent]) -> Option<Branch> {
    let mut own: Vec<&Checkout> = agents
        .iter()
        .filter(|a| a.parent.is_none())
        .filter_map(|a| a.checkout.as_ref())
        .collect();
    let first = *own.first()?;
    own.retain(|checkout| *checkout != first);
    let name = match (own.len(), &first.branch) {
        (0, Some(name)) => name.clone(),
        (0, None) => "no branch".into(),
        _ => {
            let distinct: HashSet<_> = own.iter().map(|c| (&c.branch, c.worktree)).collect();
            format!("{} branches", distinct.len() + 1)
        }
    };
    Some(Branch {
        name: name.into(),
        worktree: first.worktree,
    })
}

/// `#12` rather than `owner/repo#12`: the project says the rest.
fn short(link: &Link, count: usize) -> SharedString {
    let label = link.label();
    let label = match (&link.title, label.rsplit_once('#')) {
        (None, Some((_, number))) => format!("#{number}"),
        _ => label,
    };
    match count {
        1 => label.into(),
        _ => format!("{label} +{}", count - 1).into(),
    }
}

fn ordered(groups: HashMap<ProjectId, Group>, held: Option<&Vec<Group>>) -> Vec<Group> {
    let held = held.map(Vec::as_slice).unwrap_or_default();
    let mut threads = HashMap::new();
    let mut projects = HashMap::new();
    for (at, group) in held.iter().enumerate() {
        projects.insert(group.id, at);
        let lines = group.threads.iter().enumerate();
        // A place in one project says nothing about another.
        threads.extend(lines.map(|(at, line)| ((group.id, line.id), at)));
    }
    let place = |at: Option<&usize>| at.copied().unwrap_or(usize::MAX);
    let mut groups: Vec<Group> = groups.into_values().collect();
    for group in &mut groups {
        let id = group.id;
        let lines = &mut group.threads;
        lines.sort_by_cached_key(|line| (place(threads.get(&(id, line.id))), line.rank()));
    }
    groups.sort_by_cached_key(|group| {
        let active = |line: &Line| match line.online && line.status.is_active() {
            true => Timestamp(i64::MAX),
            false => line.status.since,
        };
        let newest = group.threads.iter().map(active).max();
        (
            place(projects.get(&group.id)),
            group.waiting() == 0,
            Reverse(newest),
            Reverse(group.id),
        )
    });
    groups
}

fn places(fleet: &Fleet, daemons: &[Known]) -> Vec<Place> {
    let place = |known: &Known| {
        let machine = fleet.machine_of(known.id);
        Place {
            daemon: known.id,
            name: machine.map_or(known.name.clone(), |m| m.name.clone().into()),
            os: machine.and_then(|m| Some(m.it.info.as_ref()?.os)),
            reach: known.reach,
        }
    };
    daemons.iter().map(place).collect()
}
