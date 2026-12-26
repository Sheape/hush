//! Delivering messages and what happens when a turn ends.
//!
//! User and agent messages go through the stored queue, so none are lost if
//! the daemon stops. [`Hub::pump`] decides when the queue moves.

use super::Hub;
use hush_core::{agent::*, event::Event, ids::*, orchestration::Orchestration, transcript::*};
use hush_harness::{Command, TurnOutcome};
use std::path::{Path, PathBuf};

/// How often agents may set each other to work in one thread without the user saying
/// anything, by starting a turn or by speaking into a running one. A stop for agents that
/// keep each other busy forever.
const MAX_UNPROMPTED: u32 = 100;

#[derive(Clone, Copy)]
pub(super) struct Turn {
    pub id: TurnId,
    pub reply_to: Option<ItemId>,
    pub watch: bool,
}

impl Hub {
    /// Queue a message and pass it on as soon as the agent can take it.
    pub(super) fn deliver(&mut self, to: AgentId, message: Message) {
        let mut paused = vec![];
        if message.from.is_none()
            && let Some(thread) = self.state.agents.get(&to).map(|a| a.thread)
            && let Some(count) = self.unprompted.remove(&thread)
            && count >= MAX_UNPROMPTED
        {
            paused = self.state.thread_agents(thread).map(|a| a.id).collect();
        }
        self.edit_agent(to, |a| a.queued.push(message));
        self.pump(to);
        // The limit held up the whole thread, so others may have messages too.
        paused.into_iter().for_each(|id| self.pump(id));
    }

    pub(super) fn pump(&mut self, id: AgentId) {
        let Some(agent) = self.state.agents.get(&id) else {
            return;
        };
        if agent.queued.is_empty() {
            return;
        }
        if agent.status.is_active() {
            return self.steer(id);
        }
        let from_user = agent.queued.iter().any(|m| m.from.is_none());
        if !from_user {
            // A stopped agent stays stopped until the user speaks to it or the mode, which
            // the user can stop as a whole, reaches its step.
            let step = agent.queued.iter().any(|m| m.kind == MessageKind::Step);
            if agent.status == AgentStatus::Stopped && !step {
                return;
            }
            if self.must_wait(agent) {
                if !self.held_back.contains(&id) {
                    self.held_back.push(id);
                }
                return;
            }
            if !self.may_go_on(id) {
                return;
            }
        }

        let agent = &self.state.agents[&id];
        let reply_to = agent.queued[0].reply_to;
        let turn = Turn {
            id: TurnId::new(),
            reply_to,
            watch: false,
        };
        let messages: Vec<_> = agent
            .queued
            .iter()
            .take_while(|m| m.reply_to == reply_to)
            .cloned()
            .collect();
        self.start_turn(id, turn, messages);
    }

    pub(super) fn start_turn(&mut self, id: AgentId, turn: Turn, messages: Vec<Message>) {
        let (mut text, images) = self.compose(&messages);
        if let Some(head) = turn.reply_to {
            let item = match self.store.item(self.state.agents[&id].thread, head) {
                Ok(Some(item)) => item,
                Ok(None) => return self.fail("Missing reply head"),
                Err(e) => return self.fail(e),
            };
            let quote = item.finished_message().unwrap_or_default();
            let quote = &quote[..quote.floor_char_boundary(4096)];
            let quote = quote.replace('\n', "\n> ");
            text = format!("[Reply to this earlier message]\n> {quote}\n\n{text}");
        }
        self.edit_agent(id, |a| {
            a.checkout = crate::git::checkout(Path::new(&a.cwd));
            if !turn.watch {
                a.queued.drain(..messages.len());
            }
            a.status = AgentStatus::Starting;
            a.problem = None;
        });
        self.look_at_project_of(id);
        self.record_prompts(id, turn, messages);
        self.prompt(id, turn, text, images);
    }

    /// Count that an agent is set to work without the user. `false` when it was too often.
    fn may_go_on(&mut self, id: AgentId) -> bool {
        let count = self
            .unprompted
            .entry(self.state.agents[&id].thread)
            .or_default();
        *count += 1;
        let count = *count;
        if count == MAX_UNPROMPTED {
            let text = format!(
                "Paused: the agents set each other to work {MAX_UNPROMPTED} times without you. \
                 Send a message to continue."
            );
            self.notice(id, NoticeLevel::Warning, text);
        }
        count < MAX_UNPROMPTED
    }

    /// Whether as many agents as allowed are at work already. Only the user may start a
    /// finished one beyond that.
    fn must_wait(&self, agent: &Agent) -> bool {
        let limits = match &self.state.threads[&agent.thread].orchestration {
            Orchestration::Orchestrator { limits, .. } | Orchestration::Team { limits, .. } => {
                limits
            }
            _ => return false,
        };
        agent.origin == AgentOrigin::Delegated
            && self.running_workers(agent.thread) >= limits.max_running as usize
    }

    pub(super) fn running_workers(&self, thread: ThreadId) -> usize {
        let agents = self.state.thread_agents(thread);
        let workers = agents.filter(|a| a.origin == AgentOrigin::Delegated);
        workers.filter(|a| a.status.is_active()).count()
    }

    /// At work, or about to be as soon as others have finished.
    pub(super) fn is_busy(&self, id: AgentId) -> bool {
        self.is_active(id) || self.held_back.contains(&id)
    }

    /// Pass messages into a running turn, if the harness can take them. Results of
    /// delegated agents wait for the turn to end.
    fn steer(&mut self, id: AgentId) {
        let agent = &self.state.agents[&id];
        let can = self.capabilities(agent.spec.harness).steer;
        let now = |m: &Message| {
            m.reply_to.is_none() && m.kind == MessageKind::Said && m.images.is_empty()
        };
        let Some((turn, commands)) = self
            .live
            .get(&id)
            .filter(|l| {
                can && !l.stopping && l.turn.is_some_and(|t| !t.watch && t.reply_to.is_none())
            })
            .and_then(|l| Some((l.turn?, l.commands.clone()?)))
        else {
            return;
        };
        let messages: Vec<Message> = agent.queued.iter().filter(|m| now(m)).cloned().collect();
        if messages.is_empty() {
            return;
        }
        let from_user = messages.iter().any(|m| m.from.is_none());
        if !from_user && !self.may_go_on(id) {
            return;
        }
        let (text, _) = self.compose(&messages);
        if commands.try_send(Command::Steer { text }).is_ok() {
            self.edit_agent(id, |a| a.queued.retain(|m| !now(m)));
            self.record_prompts(id, turn, messages);
        }
    }

    fn record_prompts(&mut self, id: AgentId, turn: Turn, messages: Vec<Message>) {
        let bodies = messages
            .into_iter()
            .map(|m| ItemBody::Prompt {
                text: m.text,
                from: m.from,
                images: m.images,
            })
            .collect::<Vec<_>>();
        for body in bodies {
            self.add_item_to(id, Some(turn), body);
        }
    }

    /// One prompt out of several messages. The user's words go as they are; anything
    /// from an agent says who sent it.
    fn compose(&self, messages: &[Message]) -> (String, Vec<PathBuf>) {
        let mut parts = Vec::with_capacity(messages.len());
        let mut images = vec![];
        for m in messages {
            images.extend(m.images.iter().map(PathBuf::from));
            parts.push(match m.from.and_then(|id| self.state.agents.get(&id)) {
                None => m.text.clone(),
                Some(_) if m.kind != MessageKind::Said => m.text.clone(),
                Some(from) => {
                    format!(
                        "[Message from {} ({})]\n{}",
                        from.persona.name, from.role, m.text
                    )
                }
            });
        }
        (parts.join("\n\n"), images)
    }

    pub(super) fn turn_failed_to_start(&mut self, id: AgentId, turn: Turn, why: String) {
        let outcome = TurnOutcome::Failed { message: why };
        self.finish(id, turn, outcome, "", false);
    }

    pub(super) fn turn_ended(&mut self, id: AgentId, outcome: TurnOutcome) {
        let Some(live) = self.live.get_mut(&id) else {
            return;
        };
        let Some(turn) = live.turn.take() else {
            return;
        };
        let reply = live.reply().to_string();
        let stopped = std::mem::take(&mut live.stopping);
        // Adapters promise to have closed these, except for subagents still at work. This
        // is for one that broke.
        let state = &self.state;
        let at_work =
            |a: &AgentId| *a != id && state.agents.get(a).is_some_and(|a| a.status.is_active());
        let asks = |r: &RequestId| state.requests.get(r).is_some_and(|r| at_work(&r.agent));
        let left = live.requests.extract_if(|_, r| !asks(r));
        let left: Vec<RequestId> = left.map(|(_, r)| r).collect();
        let open = live.unfinished(|agent| !at_work(agent));
        left.into_iter().for_each(|r| self.close_request(r));
        self.close_items(open);
        self.finish(id, turn, outcome, &reply, stopped);
    }

    /// Record how a turn ended and do what follows from it. The session, if it still
    /// exists, must be ready for the next prompt.
    pub(super) fn finish(
        &mut self,
        id: AgentId,
        turn: Turn,
        outcome: TurnOutcome,
        reply: &str,
        stopped: bool,
    ) {
        let (status, problem) = match outcome {
            _ if stopped => (AgentStatus::Stopped, None),
            TurnOutcome::Completed => (AgentStatus::Done, None),
            TurnOutcome::Interrupted => (AgentStatus::Stopped, None),
            TurnOutcome::LimitReached { message } | TurnOutcome::Failed { message } => {
                (AgentStatus::Failed, Some(message))
            }
        };
        if turn.watch {
            self.finish_watch(id, status, problem.as_deref(), reply);
        }
        if let Some(text) = problem.clone() {
            let level = NoticeLevel::Error;
            self.add_item_to(id, Some(turn), ItemBody::Notice { level, text });
        }
        self.edit_agent(id, |a| {
            a.checkout = crate::git::checkout(Path::new(&a.cwd));
            a.status = status;
            a.activity = None;
            a.problem = problem;
        });
        self.look_at_project_of(id);
        self.drop_claims(|l| l.agent == id && !l.by_user);
        self.stop_waiting(id);

        let Some(agent) = self.state.agents.get(&id) else {
            return;
        };
        if turn.watch && status == AgentStatus::Stopped {
            return;
        }
        if turn.reply_to.is_some() {
            self.settle_waits();
        } else if let (AgentOrigin::Delegated, Some(parent)) = (agent.origin, agent.parent) {
            self.report_result(parent, id, reply);
        } else {
            self.mode_step(id, status, reply);
        }
        self.pump(id);
    }

    /// Hand a delegated agent's outcome to the agent that started it.
    fn report_result(&mut self, parent: AgentId, child: AgentId, reply: &str) {
        self.queue_result(parent, child, reply);
        self.settle_waits();
        self.pump(parent);
    }

    pub(super) fn queue_result(&mut self, parent: AgentId, child: AgentId, reply: &str) {
        let agent = &self.state.agents[&child];
        let name = &agent.persona.name;
        let how = match agent.status {
            AgentStatus::Done => "finished".to_string(),
            AgentStatus::Stopped => "was stopped before finishing".to_string(),
            AgentStatus::Interrupted => "was cut off when hush restarted".to_string(),
            _ => format!(
                "failed: {}",
                agent.problem.as_deref().unwrap_or("unknown error")
            ),
        };
        let place = match &agent.checkout {
            Some(Checkout {
                branch: Some(branch),
                worktree: true,
            }) => {
                format!(
                    " Its changes are in the worktree {} on branch `{branch}`.",
                    agent.cwd
                )
            }
            _ => String::new(),
        };
        let body = if reply.is_empty() {
            "(no final message)"
        } else {
            clip(reply, RESULT_MAX)
        };
        let text = format!("[Agent {name} ({child}) {how}.{place}]\n{body}");
        let message = Message::from_agent(child, MessageKind::Result, text);
        self.edit_agent(parent, |a| {
            // A newer result of the same agent replaces one not read yet.
            a.queued
                .retain(|m| !(m.kind == MessageKind::Result && m.from == Some(child)));
            a.queued.push(message);
        });
    }

    /// Stop an agent's turn and every agent it delegated to.
    pub(super) fn interrupt(&mut self, id: AgentId) {
        // Also those that have finished: agents they started may still be at work.
        let children = self.state.children(id);
        let children = children.filter(|c| c.origin == AgentOrigin::Delegated);
        let children: Vec<AgentId> = children.map(|c| c.id).collect();
        self.stop_jobs_of(id);
        // The parent first, so that its children's results do not restart it.
        if let Some(live) = self.live.get_mut(&id).filter(|l| l.turn.is_some()) {
            if live.commands.is_none() && live.turn.is_some_and(|turn| turn.watch) {
                live.stopping = true;
                return self.session_lost(id, String::new());
            }
            if live.stopping {
                // Asked twice: it does not react, so end its process.
                self.session_lost(id, String::new());
                return children.into_iter().for_each(|c| self.interrupt(c));
            }
            live.stopping = true;
            if let Some(commands) = &live.commands {
                let _ = commands.try_send(Command::Interrupt);
            }
        } else if let Some(at) = self.config.held.iter().position(|(a, ..)| *a == id) {
            let (_, turn, _) = self.config.held.remove(at);
            self.finish(id, turn, TurnOutcome::Interrupted, "", true);
        } else if self.is_busy(id) || self.has_agents_at_work(id) {
            // Not in a turn itself, but it was to go on when something is ready.
            self.held_back.retain(|a| *a != id);
            self.set_status(id, AgentStatus::Stopped);
        }
        // Subagents its harness left at work after the turn end only with the session.
        if let Some(live) = self.live.get(&id).filter(|l| l.turn.is_none())
            && live.subagents.values().any(|s| self.is_active(*s))
        {
            self.close_session(id);
        }
        children.into_iter().for_each(|c| self.interrupt(c));
    }

    /// Whether an agent it delegated to, at any level, is running.
    pub(super) fn has_agents_at_work(&self, id: AgentId) -> bool {
        let mut children = self.state.children(id);
        children.any(|c| {
            let delegated = c.origin == AgentOrigin::Delegated;
            delegated && (self.is_busy(c.id) || self.has_agents_at_work(c.id))
        })
    }

    pub(super) fn new_persona(&self, thread: ThreadId) -> Persona {
        let seed = ItemId::new().as_uuid().as_u64_pair().1;
        let taken = self
            .state
            .thread_agents(thread)
            .map(|a| a.persona.name.as_str());
        Persona::generate(seed, taken)
    }

    pub(super) fn commit_agent(&mut self, agent: Agent) {
        self.commit(vec![Event::Agent { agent }]);
    }
}

/// Longest result passed to a parent. The whole transcript stays readable in hush.
const RESULT_MAX: usize = 16_000;

/// The end of `text`, where a final message has its conclusions.
fn clip(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
