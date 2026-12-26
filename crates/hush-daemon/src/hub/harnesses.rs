//! Which harnesses this machine has, and what is left of their plans.

use super::{Answered, Caller, Hub, caught};
use hush_core::{
    event::Event,
    harness::{AuthState, HarnessKind, HarnessStatus},
    limits::AccountLimits,
    time::Timestamp,
};
use hush_harness::{Harness, HarnessError, PlanLimits, process};
use hush_protocol::{Failure, Response};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::Instant};

/// Checks that run now and then, or when a client asks.
#[derive(Default)]
pub(super) struct Checks {
    harnesses: Check,
    limits: Check,
}

#[derive(Default)]
struct Check {
    last: Option<Instant>,
    running: bool,
    waiting: Vec<Answered>,
}

impl Check {
    fn due(&self, every: Duration) -> bool {
        !self.running && self.last.is_none_or(|at| at.elapsed() >= every)
    }

    /// Returns whether to start it. If it runs already, the reply waits for that run.
    fn begin(&mut self, reply: Option<Answered>) -> bool {
        self.waiting.extend(reply);
        !std::mem::replace(&mut self.running, true)
    }

    fn done(&mut self, outcome: Result<(), Failure>) {
        self.running = false;
        self.last = Some(Instant::now());
        for reply in self.waiting.drain(..) {
            let _ = reply.send(outcome.clone().map(|()| Response::Done));
        }
    }
}

/// Programs get installed and updated outside hush.
const HARNESSES_EVERY: Duration = Duration::from_secs(30 * 60);
/// Harnesses also report limits during turns, so this only covers use elsewhere.
const LIMITS_EVERY: Duration = Duration::from_secs(10 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

impl Hub {
    pub(super) fn check_harnesses(&mut self) {
        if self.checks.harnesses.due(HARNESSES_EVERY) {
            self.refresh_harnesses(None);
        }
        // Nobody to show them to, no reason to start seven programs.
        let watched = self.clients.values().any(|c| c.caller == Caller::User);
        if watched && self.checks.harnesses.last.is_some() && self.checks.limits.due(LIMITS_EVERY) {
            self.refresh_limits(None);
        }
    }

    pub(super) fn refresh_harnesses(&mut self, reply: Option<Answered>) {
        if !self.checks.harnesses.begin(reply) {
            return;
        }
        self.spawn(self.probes(), |hub, found| {
            let outcome = found.map(|found| hub.set_harnesses(found));
            hub.checks.harnesses.done(outcome);
        });
    }

    /// Looks at every harness on this machine.
    pub(super) fn probes(&self) -> impl Future<Output = Vec<HarnessStatus>> + use<> {
        let harnesses: Vec<_> = self.harnesses.values().cloned().collect();
        async move {
            let mut found = JoinSet::from_iter(harnesses.into_iter().map(probe))
                .join_all()
                .await;
            found.sort_by_key(|h| h.kind);
            found
        }
    }

    pub(super) fn refresh_limits(&mut self, reply: Option<Answered>) {
        if !self.checks.limits.begin(reply) {
            return;
        }
        let machine = self.state.machines.get(&self.host.machine);
        let mut asked = JoinSet::new();
        for status in machine
            .iter()
            .flat_map(|m| &m.harnesses)
            .filter(|h| h.usable())
        {
            let (Some(harness), Some(path)) = (self.harnesses.get(&status.kind), &status.path)
            else {
                continue;
            };
            let (harness, path, kind) = (harness.clone(), path.clone(), status.kind);
            // On its own, so that a bug in one adapter does not cost the others' answers.
            let answer = tokio::spawn(async move {
                let limits = harness.limits(Path::new(&path));
                let result = tokio::time::timeout(PROBE_TIMEOUT, limits).await;
                let result = result.unwrap_or(Err(HarnessError::Timeout(PROBE_TIMEOUT)));
                result.map_err(|e| e.to_string())
            });
            asked.spawn(
                async move { (kind, caught(answer).await.map_err(|e| e.message).flatten()) },
            );
        }
        self.spawn(asked.join_all(), |hub, answers| {
            let outcome = answers.map(|answers| {
                for (kind, answer) in answers {
                    match answer {
                        Ok(Some(limits)) => hub.set_limits(kind, limits),
                        Ok(None) => {}
                        Err(error) => hub.limits_failed(kind, error),
                    }
                }
            });
            hub.checks.limits.done(outcome);
        });
    }

    /// Record limits. A reading may cover only some windows, so others are kept.
    pub(super) fn set_limits(&mut self, kind: HarnessKind, new: PlanLimits) {
        let known = self.known_limits(kind, new.account.as_deref());
        let mut windows = known.map(|l| l.windows.clone()).unwrap_or_default();
        for window in new.windows {
            match windows.iter_mut().find(|w| w.label == window.label) {
                Some(slot) => *slot = window,
                None => windows.push(window),
            }
        }
        let limits = AccountLimits {
            harness: kind,
            machine: self.host.machine,
            account: new.account.or_else(|| known?.account.clone()),
            plan: new.plan.or_else(|| known?.plan.clone()),
            credits: if new.credits.is_empty() {
                known.map(|l| l.credits.clone()).unwrap_or_default()
            } else {
                new.credits
            },
            windows,
            fetched_at: Timestamp::now(),
            error: None,
        };
        self.commit(vec![Event::Limits { limits }]);
    }

    /// Keep the last reading and its age, and say why there is no newer one.
    fn limits_failed(&mut self, kind: HarnessKind, error: String) {
        let mut limits = self
            .known_limits(kind, None)
            .cloned()
            .unwrap_or(AccountLimits {
                harness: kind,
                machine: self.host.machine,
                account: None,
                plan: None,
                windows: vec![],
                credits: vec![],
                fetched_at: Timestamp::now(),
                error: None,
            });
        if limits.error.as_ref() != Some(&error) {
            limits.error = Some(error);
            self.commit(vec![Event::Limits { limits }]);
        }
    }

    /// The latest reading for the account, or for whichever one was used last.
    fn known_limits(&self, kind: HarnessKind, account: Option<&str>) -> Option<&AccountLimits> {
        let mine = |l: &&AccountLimits| l.harness == kind && l.machine == self.host.machine;
        let same = |l: &&AccountLimits| account.is_none() || l.account.as_deref() == account;
        self.state
            .limits
            .iter()
            .filter(mine)
            .filter(same)
            .max_by_key(|l| l.fetched_at)
    }
}

async fn probe(harness: Arc<dyn Harness>) -> HarnessStatus {
    let kind = harness.kind();
    let missing = |problem| HarnessStatus {
        kind,
        path: None,
        version: None,
        auth: AuthState::Unknown,
        capabilities: harness.capabilities(),
        models: vec![],
        problem,
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(program) = process::find(kind.binary(), &path) else {
        return missing(None);
    };
    let answer = tokio::spawn({
        let (harness, program) = (harness.clone(), program.clone());
        async move { tokio::time::timeout(PROBE_TIMEOUT, harness.probe(&program)).await }
    });
    let problem = match caught(answer).await {
        Ok(Ok(status)) => return status,
        Ok(Err(_)) => format!("{} did not answer in time.", kind.label()),
        Err(bug) => bug.message,
    };
    HarnessStatus {
        path: Some(program.display().to_string()),
        ..missing(Some(problem))
    }
}
