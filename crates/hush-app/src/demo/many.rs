//! Years of work: many projects with thousands of threads, to see how lists cope.

use super::state;
use hush_core::{
    agent::AgentStatus,
    ids::{AgentId, ProjectId, ThreadId},
    time::Timestamp,
};
use hush_net::client::View;
use uuid::Uuid;

const TITLES: [&str; 6] = [
    "Fix the flaky upload test",
    "Why does the first render take so long on a cold cache when nothing changed?",
    "Tidy up",
    "Move settings into one file",
    "Überarbeite die Fehlermeldungen",
    "Release notes",
];

/// The made-up fleet with `projects` more projects of `threads` threads each.
pub fn many(projects: u32, threads: u32) -> Vec<View> {
    let mut views = state::views();
    let state = &mut views[0].state;
    let project = state.projects.values().next().expect("a project").clone();
    let thread = state.threads.values().next().expect("a thread").clone();
    let agent = state.agents[&thread.lead].clone();
    let now = Timestamp::now().0;
    let mut n = 0;
    let mut id = || {
        n += 1;
        Uuid::from_u128(0x0193_0000_0000_7000_8000_0002_0000_0000 + n)
    };
    for p in 0..projects {
        let mut project = project.clone();
        project.id = ProjectId::from(id());
        project.name = format!("project-{p:02}");
        for t in 0..threads {
            let at = Timestamp(now - i64::from(p * threads + t) * 3_600_000);
            let (mut thread, mut agent) = (thread.clone(), agent.clone());
            thread.id = ThreadId::from(id());
            thread.lead = AgentId::from(id());
            thread.project = project.id;
            thread.title = TITLES[(t % 6) as usize].into();
            thread.links.clear();
            (thread.created_at, thread.updated_at) = (at, at);
            agent.id = thread.lead;
            agent.thread = thread.id;
            agent.parent = None;
            agent.persona.avatar_seed = u64::from(p * threads + t) % 40;
            agent.status = AgentStatus::Done;
            agent.updated_at = at;
            state.agents.insert(agent.id, agent);
            state.threads.insert(thread.id, thread);
        }
        state.projects.insert(project.id, project);
    }
    views
}
