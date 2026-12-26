//! What the palette offers of threads, projects and agents.

use crate::{
    command_palette::{Command, NEEDS_YOU, RECENT},
    fleet::FleetExt as _,
    nav::{self, Route, Spot},
    ui::status::ThreadStatus,
};
use gpui_kit::{App, assets::IconName};
use hush_core::{ids::ThreadId, time::Timestamp};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

/// Threads offered before anything is typed.
const RECENT_SHOWN: usize = 6;

pub fn offers(cx: &App) -> Vec<Command> {
    let fleet = cx.fleet();
    let mut agents: HashMap<ThreadId, Vec<_>> = HashMap::new();
    for agent in fleet.agents() {
        agents.entry(agent.thread).or_default().push(agent.it);
    }
    let asked: HashSet<ThreadId> = fleet.requests().map(|r| r.thread).collect();
    let here = nav::current(cx);

    let mut threads: Vec<_> = fleet
        .threads()
        .map(|thread| {
            let status = ThreadStatus::sum(agents.get(&thread.id).into_iter().flatten().copied());
            let waits = thread.online && (status.needs_you() || asked.contains(&thread.id));
            let last = match status.is_active() {
                true => Timestamp(i64::MAX),
                false => status.since.max(thread.updated_at),
            };
            (thread, waits, last)
        })
        .collect();
    threads.sort_by_key(|(thread, waits, last)| {
        (thread.archived, !waits, Reverse(*last), Reverse(thread.id))
    });

    let mut commands = Vec::with_capacity(threads.len() + agents.len());
    let mut recent = 0;
    for (place, (thread, waits, _)) in threads.iter().enumerate() {
        let id = thread.id;
        let project = fleet.project(thread.project);
        let project = project.map_or(String::new(), |p| p.name.clone());
        let detail = match thread.archived {
            true => format!("{project}, archived"),
            false => project,
        };
        let command = Command::new(
            match thread.title.trim() {
                "" => "Untitled".into(),
                title => title.replace(['\n', '\r'], " "),
            },
            IconName::MessageSquare,
            move |_, cx| nav::go(Route::Thread(id), cx),
        )
        .detail(detail)
        // The latest ones a little before the others.
        .weight(if *waits {
            6.
        } else {
            5. / (1. + place as f32 / 4.)
        });
        commands.push(if *waits && !thread.archived {
            command.group(NEEDS_YOU)
        } else if recent < RECENT_SHOWN && !thread.archived && here != Route::Thread(id) {
            recent += 1;
            command.group(RECENT)
        } else {
            command.only_found()
        });
    }
    for project in fleet.projects().filter(|project| !project.archived) {
        let id = project.id;
        commands.push(
            Command::new(project.name.clone(), IconName::Folder, move |_, cx| {
                nav::go(Route::NewThreadIn(id), cx)
            })
            .detail("New thread in this project")
            .keywords([project.path.clone()])
            .only_found(),
        );
    }
    for agent in fleet.agents() {
        let Some(thread) = fleet.thread(agent.thread) else {
            continue;
        };
        let (thread_id, id) = (agent.thread, agent.id);
        commands.push(
            Command::new(agent.persona.name.clone(), IconName::User, move |_, cx| {
                nav::go_to(thread_id, Spot::Agent(id), cx)
            })
            .detail(thread.title.clone())
            .keywords([agent.spec.harness.label()])
            // Whoever types a thread's title wants the thread, not all who work in it.
            .weight(-15.)
            .only_found(),
        );
    }
    commands
}
