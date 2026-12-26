//! How each orchestration mode starts, and what it does when one of its agents
//! finishes a turn.

use super::Hub;
use hush_core::{
    agent::*, ids::*, orchestration::Orchestration, project::ModeRun, transcript::NoticeLevel,
};

/// A message from the user.
pub(super) fn user(text: impl Into<String>, images: Vec<String>) -> Message {
    Message {
        id: MessageId::new(),
        from: None,
        text: text.into(),
        images,
        kind: MessageKind::Said,
    }
}

impl Hub {
    /// The agents the mode itself created, in order.
    pub(super) fn members(&self, thread: ThreadId) -> Vec<AgentId> {
        self.state
            .thread_agents(thread)
            .filter(|a| a.origin == AgentOrigin::Thread)
            .map(|a| a.id)
            .collect()
    }

    /// Start the mode on something the user asked for.
    pub(super) fn begin(&mut self, thread: ThreadId, request: String, images: Vec<String>) {
        let Some(mode) = self
            .state
            .threads
            .get(&thread)
            .map(|t| t.orchestration.clone())
        else {
            return;
        };
        let members = self.members(thread);
        match mode {
            Orchestration::Solo { .. } | Orchestration::Orchestrator { .. } => {
                self.deliver(members[0], user(request, images));
            }
            Orchestration::Lanes { .. } | Orchestration::Team { .. } => {
                for id in members {
                    self.deliver(id, user(request.clone(), images.clone()));
                }
            }
            Orchestration::Pipeline { stages } => {
                let text = stage_prompt(&stages[0].instructions, &request, None);
                let first = Message {
                    kind: MessageKind::Step,
                    ..user(text, images)
                };
                self.set_run(
                    thread,
                    Some(ModeRun {
                        request,
                        stage: 0,
                        round: 0,
                    }),
                );
                self.deliver(members[0], first);
            }
            Orchestration::ReviewLoop { .. } => {
                let run = ModeRun {
                    request: request.clone(),
                    stage: 0,
                    round: 1,
                };
                self.set_run(thread, Some(run));
                let first = Message {
                    kind: MessageKind::Step,
                    ..user(request, images)
                };
                self.deliver(members[0], first);
            }
        }
    }

    fn set_run(&mut self, thread: ThreadId, run: Option<ModeRun>) {
        self.edit_thread(thread, |t| t.run = run);
    }

    /// One of the mode's own agents finished a turn.
    pub(super) fn mode_step(&mut self, id: AgentId, status: AgentStatus, reply: &str) {
        let Some(thread) = self.state.agents.get(&id).map(|a| a.thread) else {
            return;
        };
        let Some(t) = self.state.threads.get(&thread) else {
            return;
        };
        let Some(run) = t.run.clone() else { return };
        let mode = t.orchestration.clone();
        let members = self.members(thread);
        let Some(place) = members.iter().position(|m| *m == id) else {
            return;
        };
        // Its step came while it was busy with something else, and is what it does next.
        let queued = &self.state.agents[&id].queued;
        if queued.iter().any(|m| m.kind == MessageKind::Step) {
            return;
        }

        match mode {
            Orchestration::Pipeline { stages } if place == run.stage as usize => {
                if status != AgentStatus::Done {
                    self.set_run(thread, None);
                    let name = &stages[place].name;
                    let text = format!("The pipeline stopped at \"{name}\".");
                    return self.notice(id, NoticeLevel::Warning, text);
                }
                let Some(next) = stages.get(place + 1) else {
                    return self.set_run(thread, None);
                };
                let text = stage_prompt(&next.instructions, &run.request, Some(reply));
                self.set_run(
                    thread,
                    Some(ModeRun {
                        stage: run.stage + 1,
                        ..run
                    }),
                );
                self.pass_on(id, members[place + 1], text);
            }
            Orchestration::ReviewLoop { max_rounds, .. } if place == run.stage as usize => {
                if status != AgentStatus::Done {
                    return self.set_run(thread, None);
                }
                if place == 0 {
                    let text = review_prompt(&run, reply);
                    self.set_run(thread, Some(ModeRun { stage: 1, ..run }));
                    return self.pass_on(id, members[1], text);
                }
                let verdict = self.live.get_mut(&id).and_then(|l| l.verdict.take());
                let (done, level, text) = match verdict {
                    Some((true, _)) => (
                        true,
                        NoticeLevel::Info,
                        format!("Accepted in round {}.", run.round),
                    ),
                    None => (
                        true,
                        NoticeLevel::Warning,
                        "The reviewer gave no verdict, so the loop stopped.".to_string(),
                    ),
                    Some((false, _)) if run.round >= max_rounds => (
                        true,
                        NoticeLevel::Warning,
                        format!("Not accepted after {max_rounds} rounds. It is yours to decide."),
                    ),
                    Some((false, notes)) => {
                        let round = run.round + 1;
                        self.set_run(
                            thread,
                            Some(ModeRun {
                                round,
                                stage: 0,
                                ..run
                            }),
                        );
                        let text = format!(
                            "The reviewer did not accept this yet. Address these notes, or say why \
                             one is wrong:\n\n{notes}"
                        );
                        self.pass_on(id, members[0], text);
                        (
                            false,
                            NoticeLevel::Info,
                            format!("Round {round} of {max_rounds}."),
                        )
                    }
                };
                self.notice(id, level, text);
                if done {
                    self.set_run(thread, None);
                }
            }
            _ => {}
        }
    }

    fn pass_on(&mut self, from: AgentId, to: AgentId, text: String) {
        self.deliver(
            to,
            Message {
                id: MessageId::new(),
                from: Some(from),
                text,
                images: vec![],
                kind: MessageKind::Step,
            },
        );
    }
}

fn stage_prompt(instructions: &str, request: &str, previous: Option<&str>) -> String {
    let mut text = format!("{}\n\nThe user's request:\n{request}", instructions.trim());
    if let Some(previous) = previous.filter(|p| !p.is_empty()) {
        text.push_str(&format!("\n\nThe previous stage's result:\n{previous}"));
    }
    text
}

fn review_prompt(run: &ModeRun, reply: &str) -> String {
    format!(
        "Review the work done for this request. Judge the files themselves (start with `git \
         status` and `git diff`), not the author's description. Do not change files. Finish by \
         calling the hush `verdict` tool: accept only if you would ship it, otherwise give \
         specific notes.\n\nRequest:\n{}\n\nAuthor's summary (round {}):\n{reply}",
        run.request, run.round
    )
}
