//! Recorded and invented probe output, through the same path as a live connection.

use hush_core::{
    fleet::{AgentLoad, CoreClass, Os},
    ids::{AgentId, MachineId},
    time::Timestamp,
};
use hush_fleet::sample::{Reading, Root, replay};
use proptest::{collection::vec, prelude::*, sample::Index};
use std::{collections::BTreeMap, fmt::Write};

const FIXTURES: [(&str, &str); 5] = [
    ("darwin-m1pro", include_str!("fixtures/darwin-m1pro.txt")),
    ("linux-busybox", include_str!("fixtures/linux-busybox.txt")),
    (
        "linux-claimed",
        include_str!("fixtures/linux-hybrid-claimed.txt"),
    ),
    ("linux-idle", include_str!("fixtures/linux-hybrid-idle.txt")),
    (
        "linux-odd",
        include_str!("fixtures/linux-odd-offline-mawk.txt"),
    ),
];

fn fixture(name: &str) -> &'static str {
    FIXTURES.iter().find(|(n, _)| *n == name).unwrap().1
}

fn read(output: &str, agents: &[Root]) -> Vec<Reading> {
    replay(MachineId::new(), [(output.as_bytes(), agents)]).unwrap()
}

fn by_pid(pid: u32) -> Root {
    Root {
        agent: AgentId::new(),
        pid: Some(pid),
        scope: None,
    }
}

/// What must hold for any input at all.
fn check_ranges(readings: &[Reading]) {
    let mut cores = 0;
    for Reading { info, sample } in readings {
        if let Some(info) = info {
            cores = info.cores.len();
        }
        assert_eq!(sample.cores.len(), cores);
        assert!(sample.cores.iter().all(|c| (0.0..=100.0).contains(c)));
        assert!((0.0..=100.0).contains(&sample.cpu_percent));
        assert!(sample.load1.is_finite() && sample.load1 >= 0.0);
        assert!(sample.memory_used <= sample.memory_total);
        for agent in &sample.agents {
            assert!((0.0..=100.0 * cores as f32).contains(&agent.cpu_percent));
            assert!(agent.processes > 0);
            for (_, percent) in &agent.cores {
                assert!((0.0..=100.0).contains(percent));
            }
        }
    }
}

fn agent_sum(sample: &hush_core::fleet::MachineSample) -> f32 {
    sample.agents.iter().map(|a| a.cpu_percent).sum()
}

#[test]
fn recordings_give_sane_loads() {
    for (name, output) in FIXTURES {
        // The first process and, below it, whichever one did the most.
        let busiest = output
            .lines()
            .filter_map(|l| l.strip_prefix("p ")?.split_once(' '))
            .max_by_key(|(_, rest)| rest.split(' ').next().unwrap().parse::<u64>().unwrap())
            .map(|(pid, _)| pid.parse().unwrap());
        let mut agents = vec![by_pid(1)];
        agents.extend(busiest.map(by_pid));
        let readings = read(output, &agents);

        let samples = output.lines().filter(|l| l.starts_with("E ")).count();
        assert_eq!(readings.len(), samples - 1, "{name}: all but the baseline");
        assert!(readings[0].info.is_some(), "{name}");
        check_ranges(&readings);
        for Reading { sample, .. } in &readings {
            assert!(!sample.agents.is_empty(), "{name}");
            assert!(sample.memory_used > 0, "{name}");
            // The odd recording has a made-up topology with fewer cores than counters.
            if name != "linux-odd" {
                let busy = sample.cpu_percent * sample.cores.len() as f32;
                let sum = agent_sum(sample);
                // The two are read a few milliseconds apart.
                assert!(sum <= busy * 1.05 + 5.0, "{name}: {sum} of {busy}");
            }
        }
    }
}

fn by_scope(scope: &str) -> Root {
    Root {
        agent: AgentId::new(),
        pid: None,
        scope: Some(scope.into()),
    }
}

#[test]
fn a_scope_is_found_by_its_owner() {
    let output = fixture("linux-claimed").replace("hush-demo-1.scope", "hush-job-7-6a.1.scope");
    for (scope, found) in [
        ("hush-job-7", true),
        ("hush-job-7-6a.1.scope", true),
        ("hush-job", true),
        ("hush-job-", false),
        ("hush-job-7-6", false),
        ("hush-job-70", false),
    ] {
        let readings = read(&output, &[by_scope(scope)]);
        assert_eq!(!readings[2].sample.agents.is_empty(), found, "{scope}");
    }
}

#[test]
fn a_claimed_scope_shows_on_its_cores() {
    let readings = read(fixture("linux-claimed"), &[by_scope("hush-demo-1.scope")]);

    let info = readings[0].info.as_ref().unwrap();
    let class = |index: usize| info.cores[index].class;
    assert_eq!(
        (class(0), class(8), class(16)),
        (
            CoreClass::Performance,
            CoreClass::Efficiency,
            CoreClass::LowPower
        )
    );
    assert_eq!(
        info.cores[5].physical, 0,
        "hyperthreads need not be neighbours"
    );

    let loads: Vec<Option<&AgentLoad>> = readings.iter().map(|r| r.sample.agents.first()).collect();
    assert!(loads[0].is_none(), "it has not started");
    for load in &loads[1..4] {
        let load = load.unwrap();
        assert_eq!(load.processes, 2);
        assert_eq!(load.cores.iter().map(|c| c.0).collect::<Vec<_>>(), [8, 9]);
    }
    for load in &loads[2..4] {
        let load = load.unwrap();
        assert!((195.0..=205.0).contains(&load.cpu_percent));
        assert!(load.cores.iter().all(|c| c.1 > 97.0));
    }
    assert!(loads[4].is_none(), "it has ended");
}

/// The scope's two loops ran for three seconds in front of us. When they end, their
/// parents are told about those seconds again.
#[test]
fn time_already_seen_is_not_counted_again_at_the_end() {
    let session = by_pid(50327);
    let readings = read(fixture("linux-claimed"), std::slice::from_ref(&session));
    let last = &readings.last().unwrap().sample;
    assert!(last.agents[0].cpu_percent < 40.0, "{:?}", last.agents[0]);
}

#[test]
fn a_mac_has_no_core_numbers_for_agents() {
    let readings = read(fixture("darwin-m1pro"), &[by_pid(1)]);
    let info = readings[0].info.as_ref().unwrap();
    assert_eq!(info.os, Os::MacOs);
    assert_eq!(info.cores[0].class, CoreClass::Efficiency);
    assert_eq!(info.cores[2].class, CoreClass::Performance);
    for reading in &readings {
        let load = &reading.sample.agents[0];
        assert!(load.cpu_percent > 100.0);
        assert!(load.cores.is_empty());
    }
}

#[test]
fn a_core_going_offline_changes_the_info() {
    let readings = read(fixture("linux-odd"), &[]);
    let infos: Vec<_> = readings.iter().map(|r| r.info.as_ref()).collect();
    let online =
        |at: usize| -> Vec<u16> { infos[at].unwrap().cores.iter().map(|c| c.index).collect() };
    assert_eq!(online(0), [0, 1, 3]);
    assert!(infos[1].is_none());
    assert_eq!(online(2), [0, 1]);
    let name = &infos[0].unwrap().hostname;
    assert!(
        name.starts_with("my box") && !name.contains(char::is_control),
        "{name:?}"
    );
}

#[test]
fn a_restart_of_the_machine_starts_over() {
    let before = fixture("linux-claimed");
    let after = before.replace("00000000-0000-4000-8000-000000000001", "another-boot");
    let agents = [by_pid(1)];
    let one = read(before, &agents).len();
    let output = [
        (before.as_bytes(), &agents[..]),
        (after.as_bytes(), &agents[..]),
    ];
    let both = replay(MachineId::new(), output).unwrap();
    assert_eq!(both.len(), 2 * one);
    check_ranges(&both);
}

fn untimed(mut readings: Vec<Reading>) -> Vec<Reading> {
    for reading in &mut readings {
        reading.sample.at = Timestamp::default();
    }
    readings
}

#[derive(Debug, Clone)]
enum Damage {
    Cut(Index, Index),
    Repeat(Index, Index),
    Byte(Index, u8),
    Number(Index, u64),
}

fn damage() -> impl Strategy<Value = Damage> {
    let at = any::<Index>;
    prop_oneof![
        (at(), at()).prop_map(|(a, b)| Damage::Cut(a, b)),
        (at(), at()).prop_map(|(a, b)| Damage::Repeat(a, b)),
        (at(), any::<u8>()).prop_map(|(a, b)| Damage::Byte(a, b)),
        (at(), any::<u64>()).prop_map(|(a, n)| Damage::Number(a, n)),
    ]
}

fn apply(damage: &Damage, output: &mut Vec<u8>) {
    let short = |a: &Index, b: &Index, len: usize| {
        let from = a.index(len);
        from..len.min(from + b.index(300))
    };
    match damage {
        _ if output.is_empty() => {}
        Damage::Cut(a, b) => drop(output.drain(short(a, b, output.len()))),
        Damage::Repeat(a, b) => {
            let piece = output[short(a, b, output.len())].to_vec();
            let at = b.index(output.len());
            output.splice(at..at, piece);
        }
        Damage::Byte(at, byte) => {
            let at = at.index(output.len());
            output[at] = *byte;
        }
        Damage::Number(at, number) => {
            let digit = |b: &u8| b.is_ascii_digit();
            let from = at.index(output.len());
            if let Some(from) = output[from..].iter().position(digit).map(|p| p + from) {
                let more = output[from..].iter().take_while(|b| digit(b)).count();
                output.splice(from..from + more, number.to_string().into_bytes());
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn damaged_output_never_gives_nonsense(
        which in 0..FIXTURES.len(),
        damages in vec(damage(), 1..30),
        cuts in vec(any::<Index>(), 0..6),
        pids in vec(prop_oneof![Just(1), Just(50327), 1..60000u32], 0..4),
    ) {
        let mut output = FIXTURES[which].1.as_bytes().to_vec();
        for damage in &damages {
            apply(damage, &mut output);
        }
        let agents: Vec<Root> = pids.into_iter().map(by_pid).collect();
        if let Ok(readings) = replay(MachineId::new(), pieces(&output, &cuts, &agents)) {
            check_ranges(&readings);
        }
    }

    #[test]
    fn it_does_not_matter_how_output_arrives(
        which in 0..FIXTURES.len(),
        cuts in vec(any::<Index>(), 0..40),
    ) {
        let output = FIXTURES[which].1.as_bytes();
        let agents = [by_pid(1), by_pid(1324)];
        let machine = MachineId::new();
        let whole = replay(machine, [(output, &agents[..])]).unwrap();
        let split = replay(machine, pieces(output, &cuts, &agents)).unwrap();
        prop_assert_eq!(untimed(whole), untimed(split));
    }
}

fn pieces<'a>(output: &'a [u8], cuts: &[Index], agents: &'a [Root]) -> Vec<(&'a [u8], &'a [Root])> {
    let mut cuts: Vec<usize> = cuts.iter().map(|c| c.index(output.len() + 1)).collect();
    cuts.sort_unstable();
    let mut pieces = Vec::new();
    let mut from = 0;
    for to in cuts.into_iter().chain([output.len()]) {
        pieces.push((&output[from..to], agents));
        from = to;
    }
    pieces
}

// A small machine that knows the truth, watched through the probe's format.

const CORES: usize = 4;

#[derive(Debug, Clone)]
enum Act {
    /// A child of the process at this index, in one of these roles.
    Fork(Index, Role),
    Exit(Index),
    /// Use a core for so long. The probe may name the wrong core.
    Burn(Index, usize, u64, Option<usize>),
    /// The same, by a child that is gone before the probe looks.
    Flash(Index, usize, u64),
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Plain,
    /// It is a new agent, known by its pid.
    Agent,
    /// It is a new agent, known by the scope it is in.
    ScopedAgent,
}

fn act() -> impl Strategy<Value = Act> {
    let role = prop_oneof![
        6 => Just(Role::Plain),
        1 => Just(Role::Agent),
        1 => Just(Role::ScopedAgent)
    ];
    let wrong = prop::option::weighted(0.2, 0..CORES);
    let at = any::<Index>;
    prop_oneof![
        4 => (at(), role).prop_map(|(i, role)| Act::Fork(i, role)),
        3 => at().prop_map(Act::Exit),
        5 => (at(), 0..CORES, 1..60u64, wrong).prop_map(|(i, c, t, w)| Act::Burn(i, c, t, w)),
        1 => (at(), 0..CORES, 1..60u64).prop_map(|(i, c, t)| Act::Flash(i, c, t)),
    ]
}

struct Process {
    ppid: u32,
    start: u64,
    tag: Option<String>,
    owner: Option<AgentId>,
    /// Its own time and that of the children it reaped.
    total: u64,
    reaped: u64,
    burned: Vec<(usize, u64)>,
    news: bool,
}

#[derive(Default)]
struct Machine {
    processes: BTreeMap<u32, Process>,
    roots: Vec<Root>,
    busy: [u64; CORES],
    now: u64,
    seq: u64,
    gone: Vec<u32>,
}

/// What really happened in one tick.
#[derive(Default)]
struct Truth {
    /// Processes, own time, and time of children too short-lived to see.
    agents: BTreeMap<AgentId, (u32, u64, u64)>,
    busy: [u64; CORES],
    seen: u64,
    misplaced: bool,
    deaths: bool,
}

impl Machine {
    fn boot() -> Self {
        let mut machine = Self::default();
        // An old agent, whose time before we looked must not show up later.
        let agent = by_pid(2);
        for (pid, ppid, total) in [(1, 0, 50), (2, 1, 90_000), (3, 2, 70_000), (4, 3, 0)] {
            machine.add(pid, ppid, None, (pid > 1).then_some(agent.agent));
            machine.processes.get_mut(&pid).unwrap().total = total;
        }
        machine.roots.push(agent);
        machine
    }

    fn add(&mut self, pid: u32, ppid: u32, tag: Option<String>, owner: Option<AgentId>) {
        let process = Process {
            ppid,
            start: self.now,
            tag,
            owner,
            total: 0,
            reaped: 0,
            burned: Vec::new(),
            news: true,
        };
        self.processes.insert(pid, process);
    }

    fn pick(&self, index: &Index) -> u32 {
        *index.get(&self.processes.keys().copied().collect::<Vec<_>>())
    }

    fn act(&mut self, act: &Act, truth: &mut Truth) {
        match act {
            Act::Exit(index) => {
                let pid = self.pick(index);
                if pid == 1 {
                    return;
                }
                let dead = self.processes.remove(&pid).unwrap();
                let parent = self.processes.get_mut(&dead.ppid).unwrap();
                parent.total += dead.total;
                parent.reaped += dead.total;
                for orphan in self.processes.values_mut().filter(|p| p.ppid == pid) {
                    orphan.ppid = 1;
                    orphan.news = true;
                }
                self.gone.push(pid);
                truth.deaths = true;
            }
            Act::Fork(index, role) => {
                let ppid = self.pick(index);
                // The lowest free one, so pids are reused all the time.
                let pid = (1..).find(|pid| !self.processes.contains_key(pid)).unwrap();
                let parent = &self.processes[&ppid];
                let (mut tag, mut owner) = (parent.tag.clone(), parent.owner);
                if !matches!(role, Role::Plain) {
                    let agent = AgentId::new();
                    owner = Some(agent);
                    let mut root = by_pid(pid);
                    root.agent = agent;
                    if matches!(role, Role::ScopedAgent) {
                        tag = Some(format!("hush-agent-{agent}-{}.1.scope", self.now));
                        root.pid = None;
                        root.scope = Some(format!("hush-agent-{agent}"));
                    }
                    self.roots.push(root);
                }
                self.add(pid, ppid, tag, owner);
            }
            Act::Burn(index, core, time, wrong) => {
                let pid = self.pick(index);
                let time = (*time).min(100 - truth.busy[*core]);
                truth.busy[*core] += time;
                truth.seen += time;
                truth.misplaced |= wrong.is_some();
                let process = self.processes.get_mut(&pid).unwrap();
                process.total += time;
                process.burned.push((wrong.unwrap_or(*core), time));
            }
            Act::Flash(index, core, time) => {
                let pid = self.pick(index);
                let time = (*time).min(100 - truth.busy[*core]);
                truth.busy[*core] += time;
                let process = self.processes.get_mut(&pid).unwrap();
                process.total += time;
                process.reaped += time;
                if let Some(owner) = process.owner {
                    truth.agents.entry(owner).or_default().2 += time;
                }
            }
        }
    }

    /// One second in the life of the machine, and what the probe says about it.
    fn second(&mut self, acts: &[Act]) -> (String, Truth) {
        let mut truth = Truth::default();
        self.now += 100;
        // Exits come first and time is used last. A process that starts and loses its
        // parent within one second cannot be traced, nor can time used right before
        // an exit, and neither is what this is about.
        let order = |act: &&Act| match act {
            Act::Exit(_) => 0,
            Act::Fork(..) => 1,
            _ => 2,
        };
        let mut acts: Vec<&Act> = acts.iter().collect();
        acts.sort_by_key(order);
        for act in acts {
            self.act(act, &mut truth);
        }

        let mut out = format!("S {} {}\n", self.seq, 5000 + self.now);
        for core in 0..CORES {
            self.busy[core] += truth.busy[core];
            let idle = self.now - self.busy[core];
            writeln!(out, "c {core} {} 0 0 {idle} 0 0 0 0", self.busy[core]).unwrap();
        }
        out += "m total=1000 avail=400\nl 1.00 1.00 1.00\n";
        let mut used = String::new();
        // Children before parents, which happens when pids wrap around.
        for (pid, process) in self.processes.iter_mut().rev() {
            if std::mem::take(&mut process.news) {
                let tag = process.tag.as_deref().unwrap_or("-");
                let (ppid, start) = (process.ppid, process.start);
                writeln!(out, "N {pid} {ppid} {start} 1000 {tag} x").unwrap();
            }
            let own: u64 = process.burned.iter().map(|b| b.1).sum();
            if let Some(owner) = process.owner {
                let load = truth.agents.entry(owner).or_default();
                load.0 += 1;
                load.1 += own;
            }
            let reaped = std::mem::take(&mut process.reaped);
            if self.seq > 0 && own + reaped > 0 {
                let places: Vec<String> = process
                    .burned
                    .iter()
                    .map(|(core, time)| format!("{core}:{time}"))
                    .collect();
                let places = if places.is_empty() {
                    "-".into()
                } else {
                    places.join(",")
                };
                writeln!(used, "p {pid} {own} {reaped} 10 {places}").unwrap();
            }
            process.burned.clear();
        }
        out += &used;
        for pid in self.gone.drain(..) {
            if !self.processes.contains_key(&pid) {
                writeln!(out, "X {pid}").unwrap();
            }
        }
        writeln!(out, "E {}", self.seq).unwrap();
        self.seq += 1;
        (out, truth)
    }
}

const HELLO: &str = "H 1 linux tick 100 4096 x86_64 9 boot test\n\
    C 0 1 - 0 0 0 0 -\nC 1 1 - 1 1 0 0 -\nC 2 1 - 2 2 0 0 -\nC 3 1 - 3 3 0 0 -\n";

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Whatever starts, ends, loses its parent or gets a used pid: every process counts
    /// for the agent it descends from, once.
    #[test]
    fn processes_stay_with_their_agent(seconds in vec(vec(act(), 0..12), 1..15)) {
        let mut machine = Machine::boot();
        let mut steps = vec![(HELLO.to_string(), Vec::new())];
        steps.push((machine.second(&[]).0, machine.roots.clone()));
        let mut truths = Vec::new();
        for acts in &seconds {
            let (output, truth) = machine.second(acts);
            steps.push((output, machine.roots.clone()));
            truths.push(truth);
        }
        let output = steps.iter().map(|(text, roots)| (text.as_bytes(), &roots[..]));
        let readings = replay(MachineId::new(), output).unwrap();
        prop_assert_eq!(readings.len(), truths.len());
        check_ranges(&readings);

        let mut deaths_before = false;
        for (Reading { sample, .. }, truth) in readings.iter().zip(&truths) {
            for (core, busy) in truth.busy.iter().enumerate() {
                prop_assert!((sample.cores[core] - *busy as f32).abs() < 0.01);
                let on_core = |a: &AgentLoad| -> f32 {
                    a.cores.iter().filter(|c| c.0 == core as u16).map(|c| c.1).sum()
                };
                let sum: f32 = sample.agents.iter().map(on_core).sum();
                prop_assert!(sum <= *busy as f32 + 0.01, "core {}: {} of {}", core, sum, busy);
            }
            let alive = truth.agents.iter().filter(|(_, load)| load.0 > 0);
            prop_assert_eq!(sample.agents.len(), alive.clone().count());
            for (agent, &(processes, own, flashes)) in alive {
                let load = sample.agents.iter().find(|a| a.agent == *agent).unwrap();
                prop_assert_eq!(load.processes, processes);
                // Time of dead children is told together with what was seen of them, or
                // with that of processes older than our watch. Then some may be missed.
                let deaths = truth.deaths || deaths_before;
                let high = own + flashes;
                let low = if deaths { own } else { high };
                prop_assert!(
                    (low as f32 - 0.01..=high as f32 + 0.01).contains(&load.cpu_percent),
                    "{} is not in {}..={}", load.cpu_percent, low, high
                );
                let placed: f32 = load.cores.iter().map(|c| c.1).sum();
                if truth.misplaced {
                    prop_assert!(placed <= own as f32 + 0.01);
                } else {
                    prop_assert!((placed - own as f32).abs() < 0.01);
                }
            }
            deaths_before = truth.deaths;
        }
    }
}
