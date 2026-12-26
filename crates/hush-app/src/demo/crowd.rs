//! Twelve machines of every kind and in every state, to see how the app copes.

use super::{live, state};
use hush_core::{
    agent::AgentStatus,
    fleet::*,
    ids::{AgentId, LeaseId, MachineId},
    time::Timestamp,
};
use hush_net::client::View;
use uuid::Uuid;

/// The made-up fleet with nine more machines.
pub fn crowd() -> Vec<View> {
    let mut views = state::views();
    let view = &mut views[0];
    let working = view.state.agents.values();
    let working = working.filter(|a| a.status == AgentStatus::Working);
    let agents: Vec<AgentId> = working.map(|a| a.id).take(9).collect();

    let id = |n: u128| Uuid::from_u128(0x0193_0000_0000_7000_8000_0001_0000_0000 + n);
    let mut add = |machine: Machine, claims: &[&str], measured: bool| {
        let id = machine.id;
        view.state.machines.insert(id, machine);
        for (nth, cores) in claims.iter().enumerate() {
            let lease = CoreLease {
                id: LeaseId::from(uuid_after(id, nth)),
                machine: id,
                agent: agents[nth % agents.len()],
                cores: cores.parse().expect("a core list"),
                reason: Some("cargo nextest run --workspace --all-features".into()),
                by_user: nth == 1,
                since: Timestamp(Timestamp::now().0 - 260_000),
            };
            view.state.leases.insert(lease.id, lease);
        }
        if measured {
            let now = Timestamp::now().0;
            let samples = (0..120)
                .rev()
                .filter_map(|second| live::sample(view, id, Timestamp(now - second * 1000)));
            let samples = samples.collect();
            view.samples.insert(id, samples);
        }
    };
    let kinds = [CoreClass::Performance, CoreClass::Efficiency];
    let offline = |reason: &str| MachineStatus::Offline {
        reason: reason.into(),
    };
    let machine = |n: u128, name: &str, os, cpu: &str, cores: Vec<Core>, gb: u64| Machine {
        id: MachineId::from(id(n)),
        name: name.into(),
        link: MachineLink::Ssh {
            destination: format!("build@{name}"),
            port: None,
        },
        accepts_jobs: true,
        info: Some(MachineInfo {
            hostname: name.into(),
            os,
            arch: "x86_64".into(),
            cpu_model: cpu.into(),
            cores,
            memory_bytes: gb << 30,
        }),
        status: MachineStatus::Online,
        harnesses: Vec::new(),
    };
    let uniform = |count, threads| cores(&[(CoreClass::Uniform, count, threads)]);
    let linux = Os::Linux;

    let claims = [
        "0-23", "24-31", "48-95", "100-107", "128-131", "140", "150-159", "170-181",
    ];
    let monolith = machine(1, "monolith", linux, "AMD EPYC 9965", uniform(192, 2), 768);
    add(monolith, &claims, true);
    let pebble = machine(2, "pebble", linux, "Intel Xeon, 2.2 GHz", uniform(4, 2), 4);
    add(pebble, &[], true);
    let long = "build-worker-europe-west4-b-preemptible-0007.lanternfish-ci.internal";
    let long = machine(
        3,
        long,
        linux,
        "AMD EPYC 7B13 at Google Cloud",
        uniform(16, 2),
        64,
    );
    add(long, &["2-9"], true);
    let studio = cores(&[(kinds[1], 8, 1), (kinds[0], 24, 1)]);
    let quartz = machine(4, "quartz", Os::MacOs, "Apple M3 Ultra", studio, 256);
    add(quartz, &["8-15"], true);

    let mut granite = machine(5, "granite", linux, "Ampere Altra", uniform(80, 1), 128);
    granite.status = offline(
        "build@granite refused the login (Permission denied (publickey)). hush cannot type \
         passwords: set up a key so that `ssh build@granite` works without asking.",
    );
    add(granite, &[], false);
    let mut marl = machine(6, "marl", linux, "", Vec::new(), 0);
    marl.info = None;
    marl.status = MachineStatus::Connecting;
    add(marl, &[], false);
    let slate = machine(7, "slate", linux, "Intel N100", uniform(4, 1), 16);
    add(slate, &[], false);
    let tuff = machine(8, "tuff", linux, "AMD Ryzen 9 7950X", uniform(32, 2), 64);
    add(tuff, &[], true);
    let mut wacke = machine(9, "wacke", linux, "Neoverse N1", uniform(8, 1), 32);
    wacke.accepts_jobs = false;
    add(wacke, &[], true);
    views
}

fn uuid_after(machine: MachineId, nth: usize) -> Uuid {
    Uuid::from_u128(machine.as_uuid().as_u128() + ((nth as u128 + 1) << 16))
}

fn cores(classes: &[(CoreClass, u16, u16)]) -> Vec<Core> {
    let mut out = Vec::new();
    for (class, count, threads) in classes {
        for i in 0..*count {
            let index = out.len() as u16;
            out.push(Core {
                index,
                physical: index - i % threads,
                class: *class,
            });
        }
    }
    out
}
