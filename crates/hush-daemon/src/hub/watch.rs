//! Only the next deadline is needed between ticks. Never queue a missed check.

use super::{Hub, client_requests::not_found, turns::Turn};
use hush_core::{
    agent::{AgentOrigin, AgentStatus, Message},
    ids::*,
    orchestration::Orchestration,
    project::Thread,
    state::State,
    time::Timestamp,
    transcript::NoticeLevel,
    watch::{Outcome, Reading, Watch, WatchKind, WatchSpec},
};
use hush_protocol::{ErrorCode, Failure, Response};
use std::collections::BTreeSet;

const UNCHANGED: &str = "HUSH_UNCHANGED";
const BLOCKED: &str = "HUSH_BLOCKED:";

#[derive(Default)]
pub(super) struct Watches {
    due: BTreeSet<(Timestamp, ThreadId)>,
}

fn deadline(thread: &Thread) -> Option<(Timestamp, ThreadId)> {
    let watch = thread.watch.as_ref()?;
    (!watch.paused).then_some((watch.next, thread.id))
}

impl Watches {
    pub fn update(&mut self, before: &Thread, after: Option<&Thread>) {
        if let Some(key) = deadline(before) {
            self.due.remove(&key);
        }
        self.due.extend(after.and_then(deadline));
    }

    pub(super) fn restore(before: &State) -> (Self, Vec<ThreadId>) {
        let mut watches = Self::default();
        let mut pause = Vec::new();
        for thread in before.threads.values() {
            let Some(key) = deadline(thread) else {
                continue;
            };
            let project = before.projects.get(&thread.project);
            let lead = before.agents.get(&thread.lead);
            if thread.archived
                || project.is_none_or(|p| !p.trusted || p.archived)
                || lead.is_none_or(|a| a.status.is_active())
            {
                pause.push(thread.id);
            } else {
                watches.due.insert(key);
            }
        }
        (watches, pause)
    }
}

impl Hub {
    pub(super) fn due_watch(&mut self, now: Timestamp) {
        let Some(&(at, id)) = self.watches.due.first() else {
            return;
        };
        if at > now {
            return;
        }
        self.watches.due.pop_first();
        if let Err(e) = self.check_watch(id) {
            if e.code == ErrorCode::Busy {
                self.edit_thread(id, |t| {
                    if let Some(w) = &mut t.watch {
                        w.next = w.spec.next_after(now);
                    }
                });
            } else {
                self.halt_watch(id);
            }
        }
    }

    fn watch_target(&self, t: &Thread, spec: &WatchSpec) -> Result<(), Failure> {
        spec.validate()
            .map_err(|why| Failure::new(ErrorCode::Invalid, why))?;
        let agent = self.agent(t.lead)?;
        if !matches!(t.orchestration, Orchestration::Solo { .. })
            || t.run.is_some()
            || agent.thread != t.id
            || agent.origin != AgentOrigin::Thread
            || agent.machine != self.host.machine
        {
            return Err(Failure::new(
                ErrorCode::Invalid,
                "Choose a solo thread on this machine.",
            ));
        }
        if t.archived || self.trusted(t.project)?.archived {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "Restore the project and thread first.",
            ));
        }
        if self
            .state
            .thread_agents(t.id)
            .any(|a| self.is_busy(a.id) || !a.queued.is_empty())
            || self.config.updating.contains(&agent.spec.harness)
        {
            return Err(Failure::new(
                ErrorCode::Busy,
                "Wait for the thread to be ready.",
            ));
        }
        self.check_send(t.lead, None, &spec.instruction, 0)?;
        Ok(())
    }

    pub(super) fn set_watch(
        &mut self,
        id: ThreadId,
        spec: Option<WatchSpec>,
    ) -> Result<Response, Failure> {
        let t = self
            .state
            .threads
            .get(&id)
            .ok_or_else(|| not_found("thread"))?;
        if let Some(spec) = &spec {
            self.watch_target(t, spec)?;
        } else {
            self.watched(id)?;
            self.halt_watch(id);
        }
        self.edit_thread(id, |t| {
            t.watch = spec.map(|s| Watch::configure(s, t.watch.take(), Timestamp::now()));
        });
        Ok(Response::Done)
    }

    fn watched(&self, id: ThreadId) -> Result<(&Thread, &Watch), Failure> {
        let t = self
            .state
            .threads
            .get(&id)
            .ok_or_else(|| not_found("thread"))?;
        Ok((t, t.watch.as_deref().ok_or_else(|| not_found("watch"))?))
    }

    pub(super) fn pause_watch(&mut self, id: ThreadId, paused: bool) -> Result<Response, Failure> {
        let (t, w) = self.watched(id)?;
        if !paused {
            self.watch_target(t, &w.spec)?;
        }
        self.edit_thread(id, |t| {
            if let Some(w) = &mut t.watch {
                w.set_paused(paused, Timestamp::now());
            }
        });
        Ok(Response::Done)
    }

    pub(super) fn halt_watch(&mut self, id: ThreadId) {
        let Ok((t, _)) = self.watched(id) else { return };
        let lead = t.lead;
        let _ = self.pause_watch(id, true);
        if self
            .live
            .get(&lead)
            .and_then(|l| l.turn)
            .is_some_and(|turn| turn.watch)
        {
            self.interrupt(lead);
        }
    }

    pub(super) fn check_watch(&mut self, id: ThreadId) -> Result<Response, Failure> {
        let (t, w) = self.watched(id)?;
        let lead = t.lead;
        if let Err(e) = self.watch_target(t, &w.spec) {
            if e.code == ErrorCode::Failed {
                self.notice(lead, NoticeLevel::Error, &e.message);
                self.reading(id, Outcome::Blocked, &e.message);
            }
            return Err(e);
        }
        let ask = match w.spec.kind {
            WatchKind::Change => format!(
                "Describe what changed. Only if you verified nothing changed, reply exactly {UNCHANGED}."
            ),
            WatchKind::Report => "Give a short report, even if nothing changed.".into(),
        };
        let prompt = format!(
            "Watch: {}\n{}\n\nCheck once, without changing anything or scheduling further checks. {ask} If you cannot check, start with {BLOCKED} and explain why.",
            w.spec.name, w.spec.instruction
        );
        let turn = Turn {
            id: TurnId::new(),
            reply_to: None,
            watch: true,
        };
        self.start_turn(lead, turn, vec![Message::user(prompt, vec![])]);
        Ok(Response::Done)
    }

    pub(super) fn finish_watch(
        &mut self,
        agent: AgentId,
        status: AgentStatus,
        error: Option<&str>,
        reply: &str,
    ) {
        let id = self.state.agents[&agent].thread;
        let Ok((_, watch)) = self.watched(id) else {
            return;
        };
        let (outcome, text) = if status != AgentStatus::Done {
            (Outcome::Blocked, error.unwrap_or("Check stopped."))
        } else if reply.is_empty() {
            (Outcome::Blocked, "The agent gave no answer.")
        } else if let Some(why) = reply.strip_prefix(BLOCKED) {
            (Outcome::Blocked, why)
        } else if watch.spec.kind == WatchKind::Report {
            (Outcome::Report, reply)
        } else if reply == UNCHANGED {
            (Outcome::Quiet, "No change.")
        } else {
            (Outcome::Changed, reply)
        };
        self.reading(id, outcome, text);
    }

    fn reading(&mut self, id: ThreadId, outcome: Outcome, text: &str) {
        let summary = if text.trim().is_empty() {
            "Could not check.".into()
        } else {
            hush_harness::prompt::one_line(text, 180)
        };
        let reading = Reading {
            at: Timestamp::now(),
            outcome,
            summary,
        };
        self.edit_thread(id, |t| {
            if let Some(w) = &mut t.watch {
                w.record(reading);
            }
        });
    }
}
