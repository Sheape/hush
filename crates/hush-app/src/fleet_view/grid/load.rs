use hush_core::{
    fleet::{MachineInfo, MachineSample, Os},
    ids::AgentId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Agent(AgentId),
    Others,
    Unknown,
}

pub type Parts = Vec<(Whose, f32)>;

pub fn split(info: &MachineInfo, sample: &MachineSample) -> Vec<Parts> {
    if sample.cores.len() != info.cores.len() {
        return Vec::new();
    }
    let loads = info.cores.iter().zip(&sample.cores);
    loads
        .map(|(core, load)| {
            let load = load.clamp(0., 100.);
            if info.os == Os::MacOs {
                return vec![(Whose::Unknown, load)];
            }
            let mut parts: Parts = Vec::new();
            for agent in &sample.agents {
                let here = agent.cores.iter().filter(|(index, _)| *index == core.index);
                let percent: f32 = here.map(|(_, percent)| percent.max(0.)).sum();
                if percent > 0. {
                    parts.push((Whose::Agent(agent.agent), percent));
                }
            }
            let agents: f32 = parts.iter().map(|(_, percent)| percent).sum();
            if agents > load {
                parts.iter_mut().for_each(|(_, p)| *p *= load / agents);
            }
            parts.push((Whose::Others, (load - agents).max(0.)));
            parts
        })
        .collect()
}

pub fn part(parts: Option<&Parts>, whose: Whose) -> f32 {
    let found = parts.and_then(|parts| parts.iter().find(|(owner, _)| *owner == whose));
    found.map_or(0., |(_, percent)| *percent)
}

pub fn total(parts: &Parts) -> f32 {
    parts.iter().map(|(_, percent)| percent).sum()
}
