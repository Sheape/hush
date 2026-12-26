//! Turns raw counters into percentages, and books processes on agents.
//!
//! Every process keeps its line of descent from the moment it is first seen. A dead
//! ancestor stays in the tree while it still says who its descendants belong to, so a
//! process never changes hands because its parent died.

use super::Root;
use hush_core::{fleet::AgentLoad, ids::AgentId};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Deeper than any real process tree. Keeps nonsense from a remote machine cheap.
const MAX_DEPTH: usize = 512;

/// How far core and process times may disagree, as a part of all time. Seen on a very
/// busy Mac.
const READING_TIME: f64 = 0.08;

/// What a machine reported since its previous tick. Process times are in units of
/// `1 / hz` seconds.
#[derive(Default)]
pub struct Tick {
    /// Changes when the machine restarts.
    pub boot: String,
    /// `born` lists every process and nothing is known about the time before.
    pub whole: bool,
    /// Seconds on a clock that only goes forward.
    pub uptime: f64,
    pub hz: f64,
    /// One entry per core of the machine's info, in its order, which is by index.
    pub cores: Vec<CoreTime>,
    pub load1: f32,
    pub memory_used: u64,
    pub memory_total: u64,
    /// New processes, and known ones whose parent or tag may have changed.
    pub born: Vec<Born>,
    pub used: Vec<Used>,
    pub placed: Vec<Placed>,
    pub gone: Vec<u32>,
}

/// Cumulative, in any unit.
#[derive(Clone, Copy)]
pub struct CoreTime {
    pub index: u16,
    pub busy: u64,
    pub idle: u64,
}

pub struct Born {
    pub pid: u32,
    pub ppid: u32,
    /// Tells processes apart that had the same pid.
    pub start: u64,
    /// The `hush-*` unit it runs in.
    pub tag: Option<Box<str>>,
}

pub struct Used {
    pub pid: u32,
    pub own: u64,
    /// The whole life's time of children reaped in this tick, including what they
    /// were already seen using.
    pub children: u64,
    pub memory: u64,
}

/// Part of `Used::own` that ran on a known core.
pub struct Placed {
    pub pid: u32,
    pub core: u16,
    pub time: u64,
}

impl Tick {
    /// Empty the lists but keep their memory.
    pub fn clear(&mut self) {
        self.whole = false;
        self.cores.clear();
        self.born.clear();
        self.used.clear();
        self.placed.clear();
        self.gone.clear();
    }
}

pub struct Load {
    pub cores: Vec<f32>,
    pub agents: Vec<AgentLoad>,
}

#[derive(Default)]
pub struct Tracker {
    boot: String,
    nodes: HashMap<u64, Node>,
    /// The living.
    by_pid: HashMap<u32, u64>,
    next: u64,
    roots: HashMap<AgentId, Bound>,
    before: Option<(f64, Vec<CoreTime>)>,
}

/// One process. Nodes are numbered, so a reused pid is a different node.
struct Node {
    ppid: u32,
    start: u64,
    parent: Option<u64>,
    tag: Option<Box<str>>,
    alive: bool,
    listed: bool,
    memory: u64,
    own: f64,
    children: f64,
    /// All time booked so far for it and the children it reaped. Infinite when it is
    /// older than our watch: what it had used by then is not known.
    booked: f64,
    /// Time of dead children that was booked while they lived. It comes back in
    /// `children` when they are reaped, in this tick or the next.
    owed: f64,
    owed_before: f64,
    owner: Option<usize>,
    settled: bool,
}

struct Bound {
    pid: u32,
    node: Option<u64>,
}

impl Tracker {
    /// `None` when there is no earlier tick to compare with.
    pub fn advance(&mut self, tick: &Tick, agents: &[Root]) -> Option<Load> {
        if self.boot != tick.boot {
            *self = Self {
                boot: tick.boot.clone(),
                ..Self::default()
            };
        }
        self.follow(tick);
        self.bind(agents);
        self.prune();

        let before = self.before.replace((tick.uptime, tick.cores.clone()));
        let (then, cores_then) = before.filter(|_| !tick.whole)?;
        let span = (tick.uptime - then) * tick.hz;
        if !(span.is_finite() && span > 0.0) {
            return None;
        }

        let cores: Vec<f32> = tick
            .cores
            .iter()
            .map(|now| {
                cores_then
                    .iter()
                    .find(|c| c.index == now.index)
                    .map_or(0.0, |then| busy_percent(then, now))
            })
            .collect();
        let busy = f64::from(cores.iter().sum::<f32>()) / 100.0 * span;
        self.book(tick, busy, cores.len() as f64 * span);
        self.settle(agents);
        let agents = self.loads(tick, agents, &cores, span);
        Some(Load { cores, agents })
    }

    /// Births, deaths and changes of parent.
    fn follow(&mut self, tick: &Tick) {
        let mut fresh = Vec::new();
        let mut dead = Vec::new();
        for born in &tick.born {
            if let Some(&id) = self.by_pid.get(&born.pid) {
                let node = self.nodes.get_mut(&id).expect("by_pid holds live nodes");
                if node.start == born.start {
                    node.ppid = born.ppid;
                    node.tag.clone_from(&born.tag);
                    node.listed = true;
                    continue;
                }
                dead.push(id);
            }
            let id = self.next;
            self.next += 1;
            self.by_pid.insert(born.pid, id);
            self.nodes.insert(id, Node::new(born, tick.whole));
            fresh.push(id);
        }
        // A list may name a child before its parent, so link when all are known.
        for id in fresh {
            let parent = self.by_pid.get(&self.nodes[&id].ppid).copied();
            if parent.is_some_and(|p| self.can_adopt(p, id)) {
                self.nodes.get_mut(&id).expect("just added").parent = parent;
            }
        }
        dead.extend(tick.gone.iter().filter_map(|pid| self.by_pid.get(pid)));
        if tick.whole {
            let missed = |id: &&u64| !self.nodes[*id].listed;
            dead.extend(self.by_pid.values().filter(missed));
        }
        for node in self.nodes.values_mut() {
            node.listed = false;
        }
        dead.sort_unstable();
        dead.dedup();
        self.bury(&dead);
        for used in &tick.used {
            if let Some(id) = self.by_pid.get(&used.pid) {
                self.nodes.get_mut(id).expect("alive").memory = used.memory;
            }
        }
    }

    /// False when `child` is already above `parent`: a list read while pids are reused,
    /// or a broken one, could make a circle.
    fn can_adopt(&self, parent: u64, child: u64) -> bool {
        let mut at = Some(parent);
        for _ in 0..MAX_DEPTH {
            match at {
                None => return true,
                Some(id) if id == child => return false,
                Some(id) => at = self.nodes[&id].parent,
            }
        }
        false
    }

    fn bury(&mut self, dead: &[u64]) {
        for id in dead {
            self.nodes.get_mut(id).expect("still kept").alive = false;
        }
        let nodes = &self.nodes;
        self.by_pid.retain(|_, id| nodes[id].alive);
        for id in dead {
            let node = &self.nodes[id];
            let known = node.booked + node.owed + node.owed_before;
            // Whoever reaps it is told its whole time: its parent, or when that died too,
            // the first living ancestor or the one who adopts orphans.
            let living = |node: &Node| {
                let id = *self.by_pid.get(&node.ppid)?;
                // Not one that was given the dead parent's pid.
                (self.nodes[&id].start <= node.start).then_some(id)
            };
            let mut at = node;
            let mut reapers = [living(at), None];
            while reapers[0].is_none() {
                let Some(up) = at.parent else { break };
                at = &self.nodes[&up];
                reapers = [living(at), self.by_pid.get(&1).copied()];
            }
            for reaper in reapers.into_iter().flatten() {
                self.nodes.get_mut(&reaper).expect("alive").owed += known;
            }
        }
    }

    /// Ties each agent's pid to the process that has it now. Only in the first tick
    /// that names it: a process that takes the pid later is a stranger.
    fn bind(&mut self, agents: &[Root]) {
        let named: HashMap<AgentId, u32> = agents
            .iter()
            .filter_map(|root| Some((root.agent, root.pid?)))
            .collect();
        self.roots
            .retain(|agent, bound| named.get(agent) == Some(&bound.pid));
        for (agent, pid) in named {
            self.roots.entry(agent).or_insert_with(|| Bound {
                pid,
                node: self.by_pid.get(&pid).copied(),
            });
        }
    }

    /// Forget the dead that no longer decide who a living process belongs to.
    fn prune(&mut self) {
        if self.nodes.len() == self.by_pid.len() {
            return;
        }
        let roots: HashSet<u64> = self.roots.values().filter_map(|b| b.node).collect();
        let decides = |id: &u64, node: &Node| {
            let above = node.parent.and_then(|p| self.nodes[&p].tag.as_ref());
            roots.contains(id) || (node.tag.is_some() && node.tag.as_ref() != above)
        };
        let idle: HashSet<u64> = self
            .nodes
            .iter()
            .filter(|(id, node)| !node.alive && !decides(id, node))
            .map(|(id, _)| *id)
            .collect();
        let mut moves = Vec::new();
        let mut parents = HashSet::new();
        for (id, node) in &self.nodes {
            let mut parent = node.parent;
            while let Some(up) = parent.filter(|up| idle.contains(up)) {
                parent = self.nodes[&up].parent;
            }
            if parent != node.parent {
                moves.push((*id, parent));
            }
            parents.extend(parent);
        }
        for (id, parent) in moves {
            self.nodes.get_mut(&id).expect("still kept").parent = parent;
        }
        self.nodes
            .retain(|id, node| node.alive || (!idle.contains(id) && parents.contains(id)));
    }

    /// Books this tick's time on the processes. Of the time that `all` cores had, they
    /// worked `busy`.
    fn book(&mut self, tick: &Tick, busy: f64, all: f64) {
        for node in self.nodes.values_mut() {
            node.own = 0.0;
            node.children = 0.0;
        }
        for used in &tick.used {
            let Some(id) = self.by_pid.get(&used.pid) else {
                continue;
            };
            let node = self.nodes.get_mut(id).expect("alive");
            node.own = used.own as f64;
            node.children = used.children as f64;
        }
        let (mut seen, mut unseen) = (0.0, 0.0);
        for node in self.nodes.values_mut() {
            node.booked += node.own + node.children;
            let owed = node.owed_before + node.owed;
            let left = (owed - node.children).max(0.0);
            node.children = (node.children - owed).max(0.0);
            node.owed_before = left.min(node.owed);
            node.owed = 0.0;
            seen += node.own;
            unseen += node.children;
        }
        // Children that could not be seen, such as those of `sudo`, bring in the time of
        // their whole life at once. No more of it can be new than the cores worked, give
        // or take what they did while the processes were read.
        let room = (busy - seen).max(0.0) + READING_TIME * all;
        if unseen > room {
            for node in self.nodes.values_mut() {
                node.children *= room / unseen;
            }
        }
    }

    /// Finds the owner of every process: the closest claim on the way up.
    fn settle(&mut self, agents: &[Root]) {
        let position = |agent: &AgentId| agents.iter().position(|root| root.agent == *agent);
        // Backwards, so that the first of two agents naming the same process has it.
        let mut by_node: Vec<(usize, u64)> = self
            .roots
            .iter()
            .filter_map(|(agent, bound)| Some((position(agent)?, bound.node?)))
            .collect();
        by_node.sort_unstable_by(|a, b| b.cmp(a));
        let by_node: HashMap<u64, usize> = by_node.into_iter().map(|(at, id)| (id, at)).collect();
        let by_scope = |tag: &str| agents.iter().position(|root| root.owns(tag));

        for node in self.nodes.values_mut() {
            node.owner = None;
            node.settled = false;
        }
        let mut path = Vec::new();
        for id in self.by_pid.values() {
            let mut at = Some(*id);
            let mut owner = None;
            while let Some(id) = at {
                let node = &self.nodes[&id];
                if node.settled {
                    owner = node.owner;
                    break;
                }
                path.push(id);
                let above = node.parent.and_then(|p| self.nodes[&p].tag.as_ref());
                let enters = node.tag.as_deref().filter(|_| node.tag.as_ref() != above);
                owner = by_node.get(&id).copied().or_else(|| by_scope(enters?));
                if owner.is_some() {
                    break;
                }
                at = node.parent;
            }
            for id in path.drain(..) {
                let node = self.nodes.get_mut(&id).expect("on the path");
                node.owner = owner;
                node.settled = true;
            }
        }
    }

    fn loads(&self, tick: &Tick, agents: &[Root], cores: &[f32], span: f64) -> Vec<AgentLoad> {
        let mut loads: Vec<AgentLoad> = agents
            .iter()
            .map(|root| AgentLoad {
                agent: root.agent,
                cpu_percent: 0.0,
                memory_bytes: 0,
                processes: 0,
                cores: Vec::new(),
            })
            .collect();
        let mut time = vec![0.0; agents.len()];
        for node in self.nodes.values().filter(|node| node.alive) {
            let Some(owner) = node.owner else { continue };
            time[owner] += node.own + node.children;
            loads[owner].processes += 1;
            loads[owner].memory_bytes = loads[owner].memory_bytes.saturating_add(node.memory);
        }

        let mut on_core = vec![0.0; cores.len()];
        let mut on_core_by: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        for placed in &tick.placed {
            let Ok(at) = tick.cores.binary_search_by_key(&placed.core, |c| c.index) else {
                continue;
            };
            on_core[at] += placed.time as f64;
            let node = self.by_pid.get(&placed.pid).map(|id| &self.nodes[id]);
            if let Some(owner) = node.and_then(|node| node.owner) {
                *on_core_by.entry((owner, at)).or_default() += placed.time as f64;
            }
        }
        for ((owner, at), time) in on_core_by {
            // A thread's time is all booked on the core it ran on last, so a core can
            // be given more than it did. Shrink everyone's share to fit.
            let did = f64::from(cores[at]) / 100.0 * span;
            let percent = time * (did / on_core[at]).min(1.0) / span * 100.0;
            if percent > 0.0 {
                loads[owner]
                    .cores
                    .push((tick.cores[at].index, percent.min(100.0) as f32));
            }
        }
        for (load, time) in loads.iter_mut().zip(time) {
            load.cpu_percent = (time / span * 100.0).min(cores.len() as f64 * 100.0) as f32;
        }
        loads.retain(|load| load.processes > 0);
        loads
    }
}

impl Node {
    fn new(born: &Born, old: bool) -> Self {
        Self {
            ppid: born.ppid,
            start: born.start,
            parent: None,
            tag: born.tag.clone(),
            alive: true,
            listed: true,
            memory: 0,
            own: 0.0,
            children: 0.0,
            booked: if old { f64::INFINITY } else { 0.0 },
            owed: 0.0,
            owed_before: 0.0,
            owner: None,
            settled: false,
        }
    }
}

fn busy_percent(then: &CoreTime, now: &CoreTime) -> f32 {
    // Linux lets the idle counters step back a little.
    let busy = now.busy.saturating_sub(then.busy) as f64;
    let idle = now.idle.saturating_sub(then.idle) as f64;
    if busy + idle > 0.0 {
        (busy / (busy + idle) * 100.0) as f32
    } else {
        0.0
    }
}
